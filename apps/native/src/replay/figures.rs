//! Regression on the real, versioned NASA paper project. A replay always
//! runs in an isolated workspace and never changes the installed sample.
use super::*;

mod long_text;

/// A chart with invisible pixels can still have valid row bindings and hit
/// targets. Exclude the header, footnote, save action and the surrounding UI.
pub(super) fn check_ink(path: &std::path::Path, stage: Bounds<Pixels>, scale: f32) -> Result<()> {
    let screen = ::image::open(path)?.into_rgb8();
    let x = |d: Pixels| (f32::from(d) * scale).round() as u32;
    let w = x(stage.size.width);
    let h = x(stage.size.height);
    let left = x(stage.left()) + w / 10;
    let top = x(stage.top()) + h / 5;
    let right = (x(stage.right()) - w / 10).min(screen.width());
    let bottom = (x(stage.bottom()) - h / 5).min(screen.height());
    ensure!(right > left && bottom > top, "missing chart area");
    let mut ink = 0u64;
    for y in top..bottom {
        for x in left..right {
            ink += u64::from(screen.get_pixel(x, y).0.into_iter().min().unwrap_or(255) < 195);
        }
    }
    ensure!(
        ink * 1500 > u64::from(right - left) * u64::from(bottom - top),
        "chart body in {} has only {ink} ink pixels",
        path.display()
    );
    Ok(())
}

fn extend(ws: &Workspace, g: &mut Workflow) -> Result<()> {
    let output = |name: &str| -> Result<String> {
        g.nodes
            .iter()
            .find(|n| n.outputs.iter().any(|p| p.port_id == name))
            .map(|n| n.node_id.clone())
            .with_context(|| format!("missing paper sample output {name}"))
    };
    let year = output("term_year_table")?;
    let counts = output("frequency_table")?;
    let docs = output("document_cluster_table")?;
    let edges = output("graph_edge_table")?;
    let mut add = |kind: &str, settings: Value, src: &str, out: &str| -> Result<String> {
        let i = g.nodes.len();
        let id = g.add(
            ws.definition(kind).context("visual catalog entry")?,
            workflow::Position {
                x: 5700. + (i % 4) as f32 * 390.,
                y: (i / 4) as f32 * 300.,
            },
        );
        let n = g.node_mut(&id).unwrap();
        for (k, v) in settings.as_object().unwrap() {
            n.config[k] = v.clone();
        }
        g.connect(src, out, &id, "table_in", &ws.port_compatibility)?;
        Ok(id)
    };
    let trend = add(
        "trend_chart",
        json!({"series_field":"term","series_focus":"laser","view_title":"laser 的年度出现次数","figure_width_mm":85,"line_style":"dashed","point_scale":85}),
        &year,
        "term_year_table",
    )?;
    add(
        "scatter_chart",
        json!({"series_field":"cluster_id","label_field":"doc_id","view_title":"论文分组与投影","point_limit":120}),
        &docs,
        "document_cluster_table",
    )?;
    let selected = add(
        "sort_rows",
        json!({"field":"tf_in_year","direction":"desc","order_type":"numeric","limit":15,"keep_ties":false}),
        &year,
        "term_year_table",
    )?;
    add(
        "heatmap_chart",
        json!({"view_title":"词年次数最高的 15 项"}),
        &selected,
        "sorted_rows",
    )?;
    let top = add(
        "sort_rows",
        json!({"field":"df","direction":"desc","order_type":"numeric","limit":8,"keep_ties":false}),
        &counts,
        "frequency_table",
    )?;
    let value = add(
        "value_chart",
        json!({"measure_field":"df","view_title":"词项覆盖篇数","font_family":"serif","figure_width_mm":170,"show_brand":false,"font_scale":105,"plot_labels":true,"y_caption":"篇数","x_caption":"覆盖篇数最高的 8 个词"}),
        &top,
        "sorted_rows",
    )?;
    add(
        "distribution_chart",
        json!({"plot_mode":"box","x_caption":"分组","series_field":"cluster_id","measure_field":"year","view_title":"各组论文的发表年份"}),
        &docs,
        "document_cluster_table",
    )?;
    add(
        "distribution_chart",
        json!({"measure_field":"year","bins":8,"view_title":"发表年份分布"}),
        &docs,
        "document_cluster_table",
    )?;
    let graph = add(
        "edge_graph",
        json!({"direction":"undirected","from_field":"term_a","to_field":"term_b","weight_field":"weight"}),
        &edges,
        "graph_edge_table",
    )?;
    let partition = add(
        "graph_partition",
        json!({"community_method":"greedy_modularity"}),
        &graph,
        "relation_edges",
    )?;
    let net = add(
        "network_chart",
        json!({"view_title":"共现网络与分组","plot_labels":true}),
        &graph,
        "relation_edges",
    )?;
    let later = add(
        "filter_rows",
        json!({"field":"year","operator":"gte","values_text":"1995"}),
        &docs,
        "document_cluster_table",
    )?;
    let pairs = add(
        "aggregate_rows",
        json!({"group_by":"year,cluster_id","new_field":"papers","aggregation":"count"}),
        &later,
        "filtered_rows",
    )?;
    add(
        "flow_chart",
        json!({"from_field":"year","to_field":"cluster_id","measure_field":"papers","flow_unit":"quantity","view_title":"1995 年以来各年份的论文归组","x_caption":"年份","y_caption":"分组","plot_labels":true}),
        &pairs,
        "grouped_rows",
    )?;
    let correlation = add(
        "correlate_columns",
        json!({"numeric_columns":"tf,df,word_length,avg_per_doc","correlation_method":"spearman"}),
        &counts,
        "frequency_table",
    )?;
    add(
        "heatmap_chart",
        json!({"row_field":"row_variable","column_field":"column_variable","measure_field":"coefficient",
        "pair_count_field":"paired_n","pair_status_field":"pair_status","pair_method_field":"correlation_method","plot_missing":"hatch","plot_mode":"correlation",
        "view_title":"论文用词指标的秩相关","x_caption":"列变量","y_caption":"行变量"}),
        &correlation,
        "correlation_table",
    )?;
    let scale = add(
        "standardize_values",
        json!({"value_field":"tf_in_year","group_by":"term","scale_method":"population","new_field":"z"}),
        &year,
        "term_year_table",
    )?;
    let terms = add(
        "filter_rows",
        json!({"field":"term","operator":"in","values_text":"laser,energy,space,solar,system,analysis,results,design,aircraft"}),
        &scale,
        "standardized_rows",
    )?;
    let window = add(
        "filter_rows",
        json!({"field":"year","operator":"gte","values_text":"1977"}),
        &terms,
        "filtered_rows",
    )?;
    add(
        "heatmap_chart",
        json!({"measure_field":"z","plot_missing":"hatch","plot_mode":"standardized","heat_domain":"signed","heat_limit":5.0,
        "view_title":"各词在有记录年份内的标准分","y_caption":"词项","x_caption":"展示年份"}),
        &window,
        "filtered_rows",
    )?;
    g.connect(
        &partition,
        "relation_groups",
        &net,
        "vertices_in",
        &ws.port_compatibility,
    )?;
    let layout = g.add(
        ws.definition("compose_report")
            .context("missing composition")?,
        workflow::Position { x: 7420., y: 2640. },
    );
    let export = g.add(
        ws.definition("save_html_report").context("missing html")?,
        workflow::Position { x: 7820., y: 2640. },
    );
    g.node_mut(&export).unwrap().config["file_prefix"] = "paper-panels".into();
    let svg = g.add(
        ws.definition("save_svg").context("missing vector output")?,
        workflow::Position { x: 7820., y: 2940. },
    );
    g.node_mut(&svg).unwrap().config["file_prefix"] = "paper-plots".into();
    for (source, port) in [(&trend, "trend_plot"), (&value, "value_plot")] {
        g.connect(source, port, &svg, "render_in", &ws.port_compatibility)?;
    }
    g.connect(
        &trend,
        "trend_plot",
        &layout,
        "figures_in",
        &ws.port_compatibility,
    )?;
    g.connect(
        &value,
        "value_plot",
        &layout,
        "figures_in",
        &ws.port_compatibility,
    )?;
    g.connect(
        &layout,
        "report_panels",
        &export,
        "report_in",
        &ws.port_compatibility,
    )?;
    Ok(())
}
impl Host {
    pub(super) fn scale_action(&self, cx: &mut AsyncApp) -> Result<String> {
        self.update(cx, |s, _, _| {
            let action = s
                .editor
                .as_ref()?
                .form
                .fields
                .iter()
                .find(|i| i.key == "action")?;
            let crate::forms::Kind::Pick(choices) = &action.kind else {
                return None;
            };
            choices
                .iter()
                .find(|(k, _)| k.starts_with("scope-"))
                .map(|(k, _)| k.clone())
        })?
        .context("missing standardization denominator action")
    }
    async fn preview_group(&self, prefix: &str, cx: &mut AsyncApp) -> Result<()> {
        let initial = self.update(cx, |s, w, cx| {
            s.choose_result("report_panels".into(), w, cx);
            s.export.clone()
        })?;
        self.ready(cx).await?;
        self.frame(&format!("{prefix}-panel-table"), cx).await?;
        self.click("preview-panel", 0, cx)?;
        self.ready(cx).await?;
        self.frame(&format!("{prefix}-panel-preview"), cx).await?;
        let area = self.visible_target("form-illustration", 0, cx)?;
        check_ink(
            &self.output.join(format!("{prefix}-panel-preview.png")),
            area,
            self.update(cx, |_, w, _| w.scale_factor())?,
        )?;
        self.click("image-scale", 0, cx)?;
        self.ready(cx).await?;
        self.frame(&format!("{prefix}-panel-zoom"), cx).await?;
        let before = area.center();
        let after = before + point(area.size.width * 0.27, px(15.));
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| {
                use capture::Pointer;
                for (event, p) in [
                    (Pointer::Move, before),
                    (Pointer::Down, before),
                    (Pointer::Drag, after),
                    (Pointer::Up, after),
                ] {
                    event.dispatch(p, w, cx);
                    w.draw(cx).clear(cx);
                }
            })
        })?;
        self.frame(&format!("{prefix}-panel-pan"), cx).await?;
        // Compare only the plotted region. The floating coach, pointer
        // and zoom button can change even if a picture never moved.
        let scale = self.update(cx, |_, w, _| w.scale_factor())?;
        let coord = |n: Pixels| (n.as_f32() * scale).round() as u32;
        let one = |name: &str| {
            ::image::open(self.output.join(format!("{prefix}-panel-{name}.png"))).map(|v| {
                v.crop_imm(
                    coord(area.left() + area.size.width * 0.10),
                    coord(area.top() + area.size.height * 0.10),
                    coord(area.size.width * 0.80),
                    coord(area.size.height * 0.80),
                )
                .to_rgb8()
            })
        };
        let zoom = one("zoom")?;
        for name in ["preview", "pan"] {
            let image = one(name)?;
            let changed = image
                .pixels()
                .zip(zoom.pixels())
                .filter(|(a, b)| a.0.iter().zip(b.0).any(|(x, y)| x.abs_diff(y) > 30))
                .count();
            ensure!(
                changed > 300,
                "panel {name} vs zoom had only {changed} changed pixels"
            );
        }
        self.click("image-scale", 0, cx)?;
        self.ready(cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.export == initial
                && s.analysis.key == "report_panels"
                && s.editor.is_none())?,
            "dismissed panel changed the selected result or receipt"
        );
        self.click("preview-panel", 0, cx)?;
        self.ready(cx).await?;
        self.submit(cx).await?;
        let receipt = self
            .update(cx, |s, _, _| s.export.clone())?
            .context("no composition export receipt")?;
        let files = rows(&receipt["files"]);
        ensure!(
            files.len() == 2 && files.iter().all(|f| f["chart_table"] == "report_panels"),
            "expected exactly a combined PNG and SVG"
        );
        for file in files {
            let path = field(file, "path");
            if file["format"] == "svg" {
                let html = std::fs::read_to_string(path)?;
                ensure!(
                    html.matches("<svg ").count() == 3
                        && html.contains("同一篇中的多次出现分别计算。")
                        && html.contains("一个词在每篇论文中最多计一次。"),
                    "composition SVG contents"
                );
            } else {
                let (w, h) = ::image::image_dimensions(path)?;
                ensure!(
                    file["format"] == "png" && w == 2142 && h > 630,
                    "incorrect print size: {w} × {h}"
                );
            }
        }
        self.frame(&format!("{prefix}-panel-saved"), cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await
    }

    async fn check_marked_export(&self, prefix: &str, cx: &mut AsyncApp) -> Result<()> {
        let (count, expected) =
            self.update(cx, |s, _, _| (s.record_count(), s.analysis.marked_rows()))?;
        self.press_tour_target(crate::coach::Subject::Control("export".into()), cx)
            .await?;
        self.ready(cx).await?;
        self.enter("scope", "marked", cx)?;
        self.enter("xlsx", "false", cx)?;
        self.enter("csv", "true", cx)?;
        self.frame(&format!("{prefix}-export-selected"), cx).await?;
        self.submit(cx).await?;
        let receipt = self
            .update(cx, |s, _, _| s.export.clone())?
            .context("selection export was not published")?;
        ensure!(
            receipt["row_selection"]["kind"] == "marked"
                && receipt["row_selection"]["total"] == count
                && receipt["row_selection"]["rows"] == expected.len()
                && receipt["tables"][0]["rows"] == expected.len()
                && rows(&receipt["files"]).len() == 1,
            "wrong exported scope: {}",
            receipt["row_selection"]
        );
        let mut csv = csv::Reader::from_path(field(&receipt["files"][0], "path"))?;
        let series = csv
            .headers()?
            .iter()
            .position(|k| k == "series")
            .context("series field")?;
        let records = csv.records().collect::<std::result::Result<Vec<_>, _>>()?;
        ensure!(
            records.len() == expected.len()
                && records
                    .iter()
                    .all(|r| matches!(r.get(series), Some("0" | "2"))),
            "unexpected unselected group in CSV"
        );
        self.frame(&format!("{prefix}-export-receipt"), cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.marked_rows())? == expected,
            "export cleared selection"
        );
        let before = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        self.click("promote-chart", 0, cx)?;
        self.ready(cx).await?;
        self.enter("kind", "select_documents", cx)?;
        self.frame(&format!("{prefix}-marked-reuse"), cx).await?;
        self.submit(cx).await?;
        self.update(cx, |s, _, _| -> Result<()> {
            let g = &s.graph.draft;
            let selected = &s.graph.selected;
            ensure!(
                g.nodes.len() == before.nodes.len() + 2
                    && g.node(selected)
                        .is_some_and(|n| n.node_type == "select_documents"),
                "reuse did not create a document selection"
            );
            let source = g
                .edges
                .iter()
                .find(|e| e.to_node == *selected && e.to_port == "table_in")
                .and_then(|e| g.node(&e.from_node))
                .context("history input not connected")?;
            ensure!(
                textflow_core::views::history_indices(&source.config)?.as_ref() == Some(&expected),
                "reuse widened or reordered the selection"
            );
            Ok(())
        })??;
        self.enter("id_field", "label", cx)?;
        self.assistant_clear(
            false,
            &[
                ("form-select-selection_mode", 0),
                ("form-select-unmatched_id", 0),
                ("form-x", 0),
            ],
            cx,
        )?;
        self.frame(&format!("{prefix}-marked-mapping"), cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == before)?,
            "undo did not restore the whole graph"
        );
        self.update(cx, |s, w, cx| s.go(Page::Results, w, cx))?;
        self.ready(cx).await?;
        Ok(())
    }
    async fn panel_editor(&self, cx: &mut AsyncApp) -> Result<()> {
        let before = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        let id = &before
            .nodes
            .iter()
            .find(|n| n.node_type == "compose_report")
            .context("no report layout")?
            .node_id;
        for (prefix, size) in [("desktop", (1280., 800.)), ("compact", (724., 501.))] {
            capture::resize(self.h, size, cx).await?;
            self.update(cx, |s, w, cx| {
                s.graph.center(id);
                s.edit_node(w, cx);
            })?;
            self.ready(cx).await?;
            self.enter("view_title", "光学会议论文的用词", cx)?;
            self.enter(
                "section_note",
                "图 01 按篇统计，图 02 按出现次数统计，两个数字不能直接相加。",
                cx,
            )?;
            self.enter("panel_place_0", "2", cx)?;
            self.enter("panel_caption_0", "同一篇中的多次出现分别计算。", cx)?;
            self.enter("panel_caption_1", "一个词在每篇论文中最多计一次。", cx)?;
            self.click("form-submit", 0, cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s
                    .editor
                    .as_ref()
                    .and_then(|e| e.error.as_ref())
                    .is_some_and(|msg| msg.contains("重复")))?,
                "panel duplicate was accepted"
            );
            self.frame(&format!("{prefix}-panel-duplicate"), cx).await?;
            ensure!(
                self.visible_target("coach-panel", 0, cx).is_err(),
                "generic help obscured the panel controls"
            );
            self.click("coach-open", 0, cx)?;
            self.ready(cx).await?;
            self.visible_target("coach-panel", 0, cx)?;
            self.click("coach-open", 0, cx)?;
            self.ready(cx).await?;
            self.enter("panel_place_1", "1", cx)?;
            self.frame(&format!("{prefix}-panel-editor"), cx).await?;
            if prefix == "desktop" {
                self.key("escape", cx)?;
                self.ready(cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.graph.draft == before)?,
                    "cancel changed layout"
                );
            } else {
                self.submit(cx).await?;
            }
        }
        self.update(cx, |s, w, cx| w.focus(&s.focus, cx))?;
        Ok(())
    }

    async fn figure_ctrl_click(&self, index: usize, cx: &mut AsyncApp) -> Result<()> {
        let id = format!("figure-hit-{index}");
        let click_count = 1;
        let modifiers = Modifiers {
            control: true,
            ..Default::default()
        };
        let position = self.visible_target(&id, 0, cx)?.center();
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| {
                capture::Pointer::Move.dispatch(position, w, cx);
                w.draw(cx).clear(cx);
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position,
                        modifiers,
                        click_count,
                        button: MouseButton::Left,
                        ..Default::default()
                    }),
                    cx,
                );
                w.draw(cx).clear(cx);
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        modifiers,
                        click_count,
                        button: MouseButton::Left,
                    }),
                    cx,
                );
                w.draw(cx).clear(cx);
            })
        })?;
        self.ready(cx).await
    }
    async fn open_comparison(&self, prefix: &str, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |s, w, cx| {
            s.go(Page::Corpus, w, cx);
            w.focus(&s.focus, cx);
        })?;
        self.ready(cx).await?;
        self.key("down", cx)?;
        self.ready(cx).await?;
        self.frame(&format!("{prefix}-doc-entry"), cx).await?;
        self.visible_target("trace-record", 0, cx)?;
        if prefix.starts_with("desktop") {
            self.key("ctrl-shift-e", cx)?;
        } else {
            self.click("trace-record", 0, cx)?;
        }
        self.ready(cx).await?;
        self.frame(&format!("{prefix}-doc-choice"), cx).await?;
        self.submit(cx).await?;
        let versions = self
            .update(cx, |s, _, _| {
                let field = s
                    .editor
                    .as_ref()?
                    .form
                    .fields
                    .iter()
                    .find(|f| f.key == "go")?;
                let crate::forms::Kind::Pick(choices) = &field.kind else {
                    return None;
                };
                choices
                    .iter()
                    .find(|(k, _)| k.starts_with("changes-"))
                    .map(|(k, _)| k.clone())
            })?
            .context("no saved token stream for document comparison")?;
        self.enter("go", &versions, cx)?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .editor
                .as_ref()
                .is_some_and(|e| e.form.title == "对照处理前后"))?,
            "document versions did not open"
        );
        Ok(())
    }
    async fn document_route(&self, prefix: &str, cx: &mut AsyncApp) -> Result<()> {
        self.open_comparison(prefix, cx).await?;
        for stage in ["normalize", "dictionary", "filter"] {
            self.enter("phase", stage, cx)?;
            self.frame(&format!("{prefix}-document-{stage}"), cx)
                .await?;
        }
        self.enter("next", "forward", cx)?;
        self.submit(cx).await?;

        let choice = self
            .update(cx, |s, _, _| {
                let field = s
                    .editor
                    .as_ref()?
                    .form
                    .fields
                    .iter()
                    .find(|i| i.key == "go")?;
                let crate::forms::Kind::Pick(choices) = &field.kind else {
                    return None;
                };
                choices
                    .iter()
                    .find(|(_, title)| title.contains("词频"))
                    .map(|(k, _)| k.clone())
            })?
            .context("no frequency table for selected paper")?;
        self.enter("go", &choice, cx)?;
        self.frame(&format!("{prefix}-doc-route"), cx).await?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .editor
                .as_ref()
                .is_some_and(|e| e.form.title == "本表选集"))?,
            "selected rows did not open"
        );
        self.frame(&format!("{prefix}-doc-subset"), cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| s.go(Page::Results, w, cx))?;
        self.ready(cx).await?;
        Ok(())
    }

    pub(super) async fn paper_figures(&self, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |s, w, cx| {
            s.send(
                Op::OpenProject,
                json!({"project_id":"project-open-papers-01"}),
                w,
                cx,
            )
        })?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| -> Result<()> {
            ensure!(
                s.pid() == "project-open-papers-01",
                "paper sample not opened"
            );
            let mut g = s.ws.workflow().unwrap().clone();
            extend(&s.ws, &mut g)?;
            s.graph.load(Some(&g), true);
            s.graph.dirty = true;
            s.go(Page::Workflow, w, cx);
            w.focus(&s.focus, cx);
            Ok(())
        })??;
        self.ready(cx).await?;
        let id = self
            .update(cx, |s, _, _| {
                s.graph
                    .draft
                    .nodes
                    .iter()
                    .find(|n| n.node_type == "correlate_columns")
                    .map(|n| n.node_id.clone())
            })?
            .context("no correlation node")?;
        for (prefix, size) in [("desktop", (1280., 800.)), ("compact", (724., 501.))] {
            capture::resize(self.h, size, cx).await?;
            self.update(cx, |s, w, cx| {
                s.graph.center(&id);
                s.edit_node(w, cx)
            })?;
            self.ready(cx).await?;
            self.frame(&format!("{prefix}-correlation-parameters"), cx)
                .await?;
            self.click("form-choose-numeric_columns", 0, cx)?;
            ensure!(self.list_ready(cx).await? >= 8, "frequency schema missing");
            self.frame(&format!("{prefix}-correlation-columns"), cx)
                .await?;
            self.key("escape", cx)?;
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s
                    .graph
                    .draft
                    .node(&id)
                    .is_some_and(|n| n.config["numeric_columns"]
                        == "tf,df,word_length,avg_per_doc"
                        && n.config["correlation_method"] == "spearman"))?,
                "correlation parameters changed after cancelling checklist"
            );
        }
        self.panel_editor(cx).await?;
        self.key("f5", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, _, _| -> Result<()> {
            let r = s.project().and_then(Project::latest).with_context(|| {
                format!(
                    "paper run not available: {:?}, {:?}",
                    s.notice.failure(),
                    s.editor.as_ref().map(|e| e.form.title.clone())
                )
            })?;
            let issues = rows(&r["node_runs"])
                .iter()
                .filter(|n| n["status"] == "failed")
                .collect::<Vec<_>>();
            ensure!(r["status"] == "completed", "failed figure: {issues:?}");
            let p = s.project().unwrap();
            let pair_table = rows(&p.results["correlation_table"]);
            ensure!(
                pair_table.len() == 16
                    && pair_table
                        .iter()
                        .all(|r| r["paired_n"] == p.result_counts["frequency_table"]),
                "correlation coverage mismatch"
            );
            let data = rows(&p.results["report_panels"]);
            ensure!(
                data.len() == 2
                    && data[0]["source_key"] == "value_plot"
                    && data[1]["source_key"] == "trend_plot",
                "wrong panel order"
            );
            let root = &s
                .ws
                .recent_projects
                .iter()
                .find(|entry| entry.id == p.id)
                .context("recent project")?
                .path;
            let file = rows(&p.results["report_files"])
                .iter()
                .filter_map(Value::as_str)
                .find(|name| name.ends_with("paper-panels.html"))
                .context("missing composition")?;
            let body = std::fs::read_to_string(root.join(file))?;
            let vectors = rows(&p.results["report_files"])
                .iter()
                .filter_map(Value::as_str)
                .filter(|file| file.contains("paper-plots-") && file.ends_with(".svg"))
                .collect::<Vec<_>>();
            ensure!(vectors.len() == 2, "linked SVG files missing");
            for file in vectors {
                let plotted = std::fs::read_to_string(root.join(file))?;
                ensure!(
                    plotted.contains("<svg")
                        && body.contains(plotted.trim())
                        && if plotted.contains("laser 的年度出现次数") {
                            plotted.contains("85mm")
                                && plotted.contains("stroke-dasharray=\"12 7\"")
                        } else {
                            plotted.contains("170mm")
                                && plotted.contains("SimSun")
                                && !plotted.contains("TextFlow Studio")
                        },
                    "diagram differs between HTML and SVG"
                );
            }
            ensure!(
                body.matches("<figcaption>").count() == 2
                    && body.contains("一个词在每篇论文中最多计一次。")
                    && body.contains("同一篇中的多次出现分别计算。"),
                "missing panel captions"
            );
            Ok(())
        })??;
        for (prefix, size) in [("desktop", (1280., 800.)), ("compact", (724., 501.))] {
            capture::resize(self.h, size, cx).await?;
            self.ready(cx).await?;
            self.document_route(prefix, cx).await?;
            self.preview_group(prefix, cx).await?;
            for key in [
                "trend_plot",
                "scatter_plot",
                "network_plot",
                "heatmap_plot",
                "heatmap_plot__2",
                "heatmap_plot__3",
                "distribution_plot",
                "distribution_plot__2",
                "flow_plot",
                "value_plot",
            ] {
                self.update(cx, |s, w, cx| {
                    s.choose_result(key.into(), w, cx);
                    if !s.showing_chart() {
                        s.toggle_chart()
                    }
                })?;
                self.ready(cx).await?;
                self.frame(&format!("{prefix}-{key}"), cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.analysis.plot_size() > 0
                        && s.analysis.plot_size() == s.record_count())?,
                    "{key}: missing GPUI chart data"
                );
                let stage = self.visible_target("figure-stage", 0, cx)?;
                check_ink(
                    &self.output.join(format!("{prefix}-{key}.png")),
                    stage,
                    self.update(cx, |_, w, _| w.scale_factor())?,
                )?;
                self.visible_target("figure-hit-0", 0, cx)?;
                if key == "network_plot" {
                    self.click("figure-hit-0", 0, cx)?;
                    self.ready(cx).await?;
                    self.click("trace-record", 0, cx)?;
                    self.ready(cx).await?;
                    self.enter("action", "vertex_rows", cx)?;
                    self.submit(cx).await?;
                    self.frame(&format!("{prefix}-network-attributes"), cx)
                        .await?;
                    ensure!(
                        self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| {
                            e.form.title == "两端的顶点属性"
                                && e.form.fields.iter().any(|i| i.value.contains("共 2 条"))
                                && e.form.fields.iter().any(|i| i.value.contains("group_id"))
                        }))?,
                        "wrong endpoint attributes"
                    );
                    self.key("escape", cx)?;
                    self.ready(cx).await?;
                }
                if key == "heatmap_plot__3" {
                    let index = self
                        .update(cx, |s, _, _| {
                            (0..s.record_count()).find(|&i| {
                                s.cell(i, "series") == "laser" && s.cell(i, "label") == "1982"
                            })
                        })?
                        .context("no 1982 laser observation on standardized heatmap")?;
                    self.click(&format!("figure-hit-{index}"), 0, cx)?;
                    self.ready(cx).await?;
                    self.click("trace-record", 0, cx)?;
                    self.ready(cx).await?;
                    let scope = self.scale_action(cx)?;
                    self.enter("action", &scope, cx)?;
                    self.frame(&format!("{prefix}-scale-point"), cx).await?;
                    self.submit(cx).await?;
                    self.frame(&format!("{prefix}-scale-group"), cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| {
                            e.form.title == "组内有效记录与原文"
                                && e.form.fields.iter().any(|i| {
                                    i.value.contains("110 篇") && i.value.contains("112 次")
                                })
                        }))?,
                        "wrong denominator after heatmap filter"
                    );
                    self.key("escape", cx)?;
                    self.ready(cx).await?;
                }
                if key == "distribution_plot" {
                    self.figure_ctrl_click(0, cx).await?;
                    self.figure_ctrl_click(2, cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| s.analysis.marked_rows().len())? == 2,
                        "Ctrl should select two visible boxes"
                    );
                    self.frame(&format!("{prefix}-box-selection"), cx).await?;
                    self.click("trace-record", 0, cx)?;
                    self.ready(cx).await?;
                    self.enter("action", "related-scatter_plot", cx)?;
                    self.submit(cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| {
                            let selected = s.analysis.marked_rows();
                            let expected = (0..s.record_count())
                                .filter(|&i| {
                                    matches!(s.cell(i, "series").as_str(), Some("0" | "2"))
                                })
                                .collect::<Vec<_>>();
                            s.analysis.key == "scatter_plot"
                                && !expected.is_empty()
                                && expected.len() < s.record_count()
                                && selected == expected
                        })?,
                        "selected boxes must reach exactly the sampled points in their groups"
                    );
                    self.frame(&format!("{prefix}-linked-scatter"), cx).await?;
                    let search = self.visible_target("grid-tools", 0, cx)?;
                    let count = self.visible_target("grid-tools", 1, cx)?;
                    let promote = self.visible_target("promote-chart", 0, cx)?;
                    ensure!(
                        search.size.width >= px(40.)
                            && !search.intersects(&count)
                            && !count.dilate(px(1.)).intersects(&promote),
                        "search {search:?}, marked count {count:?} and reuse {promote:?} must be separate"
                    );
                    self.check_marked_export(prefix, cx).await?;
                }
                if key == "value_plot" {
                    self.figure_ctrl_click(0, cx).await?;
                }
                if key == "trend_plot" {
                    self.click("coach-open", 0, cx)?;
                    self.ready(cx).await?;
                    self.visible_target("coach-panel", 0, cx)?;
                    ensure!(
                        self.update(cx, |s, _, _| s.orb_reference_hint().is_none())?,
                        "unrelated sample advice on figure"
                    );
                    self.frame(&format!("{prefix}-trend-help"), cx).await?;
                    self.click("coach-open", 0, cx)?;
                    self.ready(cx).await?;
                    self.click("figure-hit-0", 0, cx)?;
                    self.ready(cx).await?;
                    self.click("trace-record", 0, cx)?;
                    self.ready(cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                            .form
                            .fields
                            .iter()
                            .any(|f| f.value.contains("NTRS-"))))?,
                        "no evidence for annual point"
                    );
                    self.frame(&format!("{prefix}-trend-proof"), cx).await?;
                    self.enter("action", "doc-0", cx)?;
                    self.submit(cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| s
                            .editor
                            .as_ref()
                            .is_some_and(|e| e.form.title == "文档去向"))?,
                        "cannot follow a contribution back to its document"
                    );
                    self.key("escape", cx)?;
                    self.ready(cx).await?;
                }
            }
            self.click("save-current-chart", 0, cx)?;
            self.ready(cx).await?;
            let receipt = self
                .update(cx, |s, _, _| s.export.clone())?
                .context("missing bar chart export")?;
            let dir = PathBuf::from(field(&receipt, "export_dir"));
            let saved: Value = serde_json::from_slice(&fs::read(dir.join("当前图.json"))?)?;
            ensure!(
                saved["view"]["plot"]["kind"] == "mapped"
                    && saved["view"]["highlighted"]
                        .as_array()
                        .is_some_and(|items| items.len() == 1)
                    && fs::read_to_string(dir.join("当前图.svg"))?.contains("词项覆盖篇数")
                    && fs::read_to_string(dir.join("当前图.svg"))?.contains("170mm")
                    && fs::read_to_string(dir.join("当前图.svg"))?.contains("aria-label=\"选集\""),
                "current plot differs from preview"
            );
            self.key("escape", cx)?;
            self.ready(cx).await?;
            self.update(cx, |s, w, cx| {
                s.choose_result("frequency_table".into(), w, cx)
            })?;
            self.ready(cx).await?;
            let before = self.update(cx, |s, _, _| s.graph.draft.clone())?;
            self.click("promote-chart", 0, cx)?;
            self.ready(cx).await?;
            self.frame(&format!("{prefix}-promote"), cx).await?;
            self.key("escape", cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft == before)?,
                "cancel changed the graph"
            );
            self.click("promote-chart", 0, cx)?;
            self.ready(cx).await?;
            self.enter("kind", "word_cloud", cx)?;
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.page == Page::Workflow
                    && s.graph.draft.nodes.len() == before.nodes.len() + 3
                    && s.graph
                        .draft
                        .node(&s.graph.selected)
                        .is_some_and(|n| n.node_type == "map_terms")
                    && s.editor.is_some())?,
                "history plot mapping did not open"
            );
            self.frame(&format!("{prefix}-promote-mapping"), cx).await?;
            self.key("escape", cx)?;
            self.ready(cx).await?;
            self.key("ctrl-z", cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft == before)?,
                "promotion should be a single undo"
            );
            self.update(cx, |s, w, cx| {
                let id = s
                    .graph
                    .draft
                    .nodes
                    .iter()
                    .find(|n| n.node_type == "trend_chart")
                    .unwrap()
                    .node_id
                    .clone();
                s.graph.tree_hidden = false;
                s.graph.center(&id);
                w.focus(&s.focus, cx);
                cx.notify();
            })?;
            self.frame(&format!("{prefix}-local-action"), cx).await?;
            self.click("run-target", 0, cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.form.title == "运行到这里"))?,
                "missing local plan"
            );
            self.frame(&format!("{prefix}-local-plan"), cx).await?;
            self.key("escape", cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft == before
                    && s.project().unwrap().latest().unwrap()["target_scope"].is_null())?,
                "canceling scope changed results"
            );
        }
        self.key("shift-f5", cx)?;
        self.ready(cx).await?;
        self.submit(cx).await?;
        self.ready(cx).await?;
        self.update(cx, |s, _, _| -> Result<()> {
            let r = s.project().unwrap().latest().context("targeted result")?;
            ensure!(
                r["target_scope"]["outputs"][0]["result_key"] == "trend_plot"
                    && s.analysis.key == "trend_plot"
                    && s.page == Page::Results,
                "target was not selected"
            );
            ensure!(
                rows(&r["node_runs"])
                    .iter()
                    .all(|n| !field(n, "node_type").starts_with("save_")
                        && n["node_type"] != "document_clustering"),
                "unrelated output in scope"
            );
            Ok(())
        })??;
        self.frame("compact-local-result", cx).await?;
        self.continue_chart(cx).await?;
        self.combination_experiment(cx).await?;
        self.long_document(cx).await
    }

    async fn continue_chart(&self, cx: &mut AsyncApp) -> Result<()> {
        let (local, run, g, trend, expected) = self.update(cx, |s, w, cx| {
            s.go(Page::Workflow, w, cx);
            let id = s
                .graph
                .draft
                .nodes
                .iter()
                .find(|n| n.node_type == "trend_chart")
                .unwrap()
                .node_id
                .clone();
            s.graph.tree_hidden = false;
            s.graph.center(&id);
            w.focus(&s.focus, cx);
            let project = s.project().unwrap();
            (
                field(project.latest().unwrap(), "run_id").to_owned(),
                field(
                    project
                        .run_history
                        .iter()
                        .rev()
                        .find(|r| {
                            r["target_scope"].is_null()
                                && rows(&r["node_runs"])
                                    .iter()
                                    .any(|n| n["node_type"] == "compose_report")
                        })
                        .unwrap(),
                    "run_id",
                )
                .to_owned(),
                s.graph.draft.clone(),
                id,
                project.results["trend_plot"].clone(),
            )
        })?;
        for (prefix, size) in [("desktop", (1280., 800.)), ("compact", (724., 501.))] {
            capture::resize(self.h, size, cx).await?;
            self.ready(cx).await?;
            self.visible_target("resume-node", 0, cx)?;
            self.click("resume-node", 0, cx)?;
            self.ready(cx).await?;
            // The local run has the trend's own input, but not the value
            // chart feeding the second panel. Do not silently mix runs.
            self.enter("basis", &local, cx)?;
            self.submit(cx).await?;
            self.ready(cx).await?;
            self.frame(&format!("{prefix}-resume-unavailable"), cx)
                .await?;
            ensure!(
                self.update(cx, |s, _, _| s
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.form.title == "请重新核对起点")
                    && s.project().unwrap().latest().unwrap()["run_id"] == local)?,
                "mixed two source runs"
            );
            self.click("form-back", 0, cx)?;
            self.ready(cx).await?;
            self.enter("basis", &run, cx)?;
            self.frame(&format!("{prefix}-resume-input"), cx).await?;
            self.submit(cx).await?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                    .form
                    .title
                    == "核对接续范围"
                    && e.form
                        .fields
                        .iter()
                        .any(|v| v.value.contains("term_year_table"))))?,
                "historical resume omitted the real yearly table"
            );
            self.frame(&format!("{prefix}-resume-plan"), cx).await?;
            self.click("form-back", 0, cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                    .form
                    .fields
                    .iter()
                    .any(|v| v.key == "basis" && v.value == run)))?,
                "back lost the chosen history"
            );
            self.key("escape", cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft == g
                    && s.project().unwrap().latest().unwrap()["run_id"] == local)?,
                "cancel changed history or draft"
            );
        }
        self.key("ctrl-f5", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .editor
                .as_ref()
                .is_some_and(|e| e.form.title == "从这里继续"))?,
            "Ctrl+F5 did not reach the workflow shortcut handler"
        );
        self.enter("basis", &run, cx)?;
        self.submit(cx).await?;
        self.ready(cx).await?;
        self.submit(cx).await?;
        self.ready(cx).await?;
        self.update(cx, |s, _, _| -> Result<()> {
            let p = s.project().context("project disappeared")?;
            let completed = p.latest().context("run disappeared")?;
            let start = &completed["target_scope"]["resume"];
            ensure!(
                start["node_id"] == trend
                    && start["run_id"] == run
                    && rows(&completed["node_runs"]).len() == 5
                    && rows(&start["anchors"]).len() == 2
                    && rows(&completed["node_runs"])
                        .iter()
                        .all(|n| !field(n, "node_type").starts_with("save_")),
                "unexpected resumption {start}"
            );
            ensure!(
                s.page == Page::Results
                    && s.analysis.key == "report_panels"
                    && p.results["trend_plot"] == expected
                    && s.ws.workflow().is_some_and(|wf| *wf == g),
                "historical trend changed or replaced the original graph"
            );
            Ok(())
        })??;
        self.frame("compact-resume-result", cx).await?;
        Ok(())
    }

    async fn combination_experiment(&self, cx: &mut AsyncApp) -> Result<()> {
        let (sort, dist, old_count) = self.update(cx, |s, w, cx| -> Result<_> {
            s.go(Page::Experiments, w, cx);
            let g = s.ws.workflow().context("saved graph")?;
            let sort = g
                .nodes
                .iter()
                .find(|n| n.node_type == "sort_rows")
                .context("sort")?;
            let dist = g
                .nodes
                .iter()
                .find(|n| {
                    n.node_type == "distribution_chart" && n.config["plot_mode"] == "histogram"
                })
                .context("histogram")?;
            let id = (
                format!("{}\nlimit", sort.node_id),
                format!("{}\nbins", dist.node_id),
                s.project().unwrap().experiment_specs.len(),
            );
            ensure!(!s.graph.dirty, "graph still dirty after local run");
            Ok(id)
        })??;
        for (prefix, size) in [("desktop", (1280., 800.)), ("compact", (724., 501.))] {
            capture::resize(self.h, size, cx).await?;
            self.ready(cx).await?;
            self.press_tour_target(crate::coach::Subject::Control("grid-experiment".into()), cx)
                .await?;
            self.ready(cx).await?;
            self.enter("name", "词年入选数与发表年份分箱", cx)?;
            self.enter("axis0", &sort, cx)?;
            self.enter("axis1", &dist, cx)?;
            self.frame(&format!("{prefix}-grid-axes"), cx).await?;
            self.submit(cx).await?;
            self.enter("v0", "8\n15", cx)?;
            self.enter("v1", "6\n10", cx)?;
            self.frame(&format!("{prefix}-grid-values"), cx).await?;
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.form.title.contains("核对参数表")))?,
                "grid preview did not open"
            );
            self.frame(&format!("{prefix}-grid-preview"), cx).await?;
            self.click("form-back", 0, cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, cx| s
                    .editor
                    .as_ref()
                    .and_then(|e| e.exercise_text("v0", cx))
                    .as_deref()
                    == Some("8\n15"))?,
                "grid values lost after back"
            );
            self.submit(cx).await?;
            if prefix == "desktop" {
                self.key("escape", cx)?;
                self.ready(cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.project().unwrap().experiment_specs.len()
                        == old_count)?,
                    "cancel saved an experiment"
                );
            } else {
                self.submit(cx).await?;
            }
        }
        let baseline = self.update(cx, |s, _, cx| -> Result<_> {
            let specs = &s.project().unwrap().experiment_specs;
            ensure!(specs.len() == old_count + 1, "experiment not saved");
            let i = specs
                .iter()
                .position(|p| p["name"] == "词年入选数与发表年份分箱")
                .context("grid missing")?;
            ensure!(rows(&specs[i]["variant_matrix"]).len() == 4);
            s.grid.items.selected = Some(i);
            cx.notify();
            Ok(s.project().unwrap().run_history.len())
        })??;
        self.frame("compact-grid-saved", cx).await?;
        self.press_tour_target(crate::coach::Subject::Control("run-experiment".into()), cx)
            .await?;
        self.ready(cx).await?;
        self.frame("compact-grid-confirm", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.confirm.active())?,
            "expected confirmation"
        );
        self.key("escape", cx)?;
        self.settle_confirmation(false, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.project().unwrap().run_history.len()
                == baseline)?,
            "cancel published runs"
        );
        self.press_tour_target(crate::coach::Subject::Control("run-experiment".into()), cx)
            .await?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.confirm.active())?,
            "second confirmation missing"
        );
        self.key("enter", cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.confirm.active() && s.busy.is_none())?,
            "unfocused key accepted a run"
        );
        self.key("right", cx)?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, _, _| -> Result<()> {
            let history = &s.project().unwrap().run_history;
            ensure!(
                history.len() == baseline + 4,
                "expected 4 variants, got {} ({:?})",
                history.len() - baseline,
                s.notice.failure()
            );
            for (i, r) in history[baseline..].iter().enumerate() {
                ensure!(
                    r["status"] == "completed" && r["variant_index"] == i,
                    "incorrect variant {i}"
                );
            }
            Ok(())
        })??;
        self.frame("compact-grid-runs", cx).await?;
        self.update(cx, |s, w, cx| {
            s.go(Page::Results, w, cx);
            s.choose_result("frequency_table".into(), w, cx);
        })?;
        for (prefix, size) in [("desktop", (1280., 800.)), ("compact", (724., 501.))] {
            capture::resize(self.h, size, cx).await?;
            self.ready(cx).await?;
            self.frame(&format!("{prefix}-profile-tools"), cx).await?;
            self.click("profile-artifact", 0, cx)?;
            self.ready(cx).await?;
            self.enter("profile_column", "tf", cx)?;
            self.frame(&format!("{prefix}-profile"), cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                    .form
                    .fields
                    .iter()
                    .any(
                        |v| v.value.contains("仅计 398 个数值") && v.value.contains("最大 112")
                    )))?,
                "profile should be calculated over the saved table, not the preview"
            );
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                    .form
                    .fields
                    .iter()
                    .any(|v| v.value.contains("上次输出 · 398 行")
                        && v.value.matches("最大 112").count() == 2)))?,
                "profile comparison lost selection"
            );
            self.frame(&format!("{prefix}-profile-diff"), cx).await?;
            self.key("escape", cx)?;
            self.ready(cx).await?;
        }
        Ok(())
    }
}
