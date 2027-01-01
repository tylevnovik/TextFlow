use super::*;
use crate::forms::FieldRole;
mod evidence;
mod inspector;
mod panels;
mod profile;
#[derive(Default)]
pub struct History {
    pub index: usize,
    pub tab: usize,
    pub artifact: results::Complete,
    pub artifact_id: String,
    pub more: bool,
    pub open_only: bool,
}
impl History {
    pub fn sync(&mut self, ws: &Workspace, op: Op) {
        let n = ws
            .current_project
            .as_ref()
            .map_or(0, |pr| pr.run_history.len());
        if self.index >= n
            || matches!(
                op,
                Op::RunWorkflow | Op::RunExperimentMatrix | Op::LoadWorkspace | Op::OpenProject
            )
        {
            self.index = n.saturating_sub(1);
            self.tab = 0;
            self.artifact = Default::default();
            self.artifact_id.clear();
        }
    }
}
impl Studio {
    pub fn open_reviews(&self) -> usize {
        self.project().map_or(0, |pr| {
            pr.review_tasks
                .iter()
                .filter(|r| r["status"] == "open")
                .count()
        })
    }
}
pub fn review_label(s: &str) -> &str {
    match s {
        "keyword_merge" => "关键词合并",
        "institution_merge" => "机构归并",
        "cluster_rename" => "聚类命名",
        "document_patch" => "文档修订",
        "dictionary_patch" => "词条修订",
        "semantic_stance" => "立场核定",
        "semantic_sentiment" => "情感核定",
        "semantic_zero_shot" => "分类核定",
        _ => s,
    }
}
mod comparison;
mod experiments;
mod plan;
mod reviews;

pub(crate) fn run_name(run: &Value, i: usize) -> String {
    let label = field(run, "variant_label");
    let time = timestamp(field(run, "started_at"));
    if label.is_empty() {
        format!("#{} · {time}", i + 1)
    } else {
        format!("#{} · {} · {time}", i + 1, clip(label, 10))
    }
}

fn history_columns(tab: usize, wide: bool) -> grid::Columns {
    use grid::columns;
    match tab {
        0 if wide => columns(&[
            ("started_at", "开始时间", 21.),
            ("workflow_name", "工作流", 22.),
            ("run_mode", "运行模式", 14.),
            ("processed_document_count", "处理文档", 12.),
            ("variant_label", "实验方案", 17.),
            ("status", "状态", 12.),
        ]),
        0 => columns(&[
            ("started_at", "开始时间", 31.),
            ("workflow_name", "工作流", 30.),
            ("processed_document_count", "文档", 16.),
            ("status", "状态", 20.),
        ]),
        1 if wide => columns(&[
            ("label", "节点", 20.),
            ("status", "状态", 11.),
            ("duration_ms", "耗时 (ms)", 14.),
            ("cache_hit", "缓存命中", 12.),
            ("output_summary", "输出摘要", 42.),
        ]),
        1 => columns(&[
            ("label", "节点", 27.),
            ("status", "状态", 17.),
            ("duration_ms", "毫秒", 14.),
            ("output_summary", "输出摘要", 42.),
        ]),
        2 => columns(&[
            ("timestamp", "时间", if wide { 19. } else { 28. }),
            ("level", "级别", 12.),
            ("step", "阶段", 16.),
            ("message", "信息", if wide { 53. } else { 44. }),
        ]),
        _ => columns(&[
            ("node_id", "输出节点", 28.),
            ("kind", "类型", 16.),
            ("row_count", "行数", 12.),
            ("preview_rows", "预览行数", 13.),
            ("artifact_id", "产物编号", 31.),
        ]),
    }
}
impl Studio {
    pub fn run_tab(&mut self, tab: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.history.tab = tab;
        reset(&self.aux);
        if tab != 4 {
            self.history.artifact = Default::default();
        }
        self.grid.reset();
        self.clear_query(w, cx);
        w.focus(&self.focus, cx);
        cx.notify()
    }

    pub(crate) fn run_columns(&self, wide: bool) -> grid::Columns {
        let tab = self.history.tab;
        if tab == 4 {
            self.history.artifact.default_columns(self.panel_width)
        } else {
            history_columns(tab, wide)
        }
    }

    pub fn runs(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(pr) = self.project() else {
            return div();
        };
        let runs = &pr.run_history;
        let attempts = || {
            overview::tutorial::probe(
                "run-attempts",
                button("run-attempts", Icon::FileClock, "尝试记录", false, cx)
                    .guided(self, p)
                    .on_click(
                        cx.listener(|s, _, w, cx| s.send(Op::ListRunAttempts, json!({}), w, cx)),
                    ),
            )
        };
        let Some(run) = runs.get(self.history.index) else {
            return col().flex_1().items_center().justify_center().gap(px(12.))
                .child(blank(
                    Icon::FileClock,
                    "还没有运行记录",
                    "运行工作流后，可在这里检查每个节点的输入输出、耗时、缓存和日志。未提交的运行请看尝试记录。",
                    p,
                )).child(attempts()).pb(px(24.));
        };
        let wide = self.panel_width > 822.;
        let tab = self.history.tab;
        let mut tabs = Tabs::new("history-tabs", row().gap(px(3.)));
        for (i, label, target) in [
            (0, "运行", "history-tab-0"),
            (1, "节点", "history-tab-1"),
            (2, "日志", "history-tab-2"),
            (3, "产物", "history-tab-3"),
            (5, "计划", "history-tab-5"),
        ] {
            let active = tab == i || tab == 4 && i == 3;
            tabs.item(
                active,
                self.coach_frame(target, row(), p)
                    // The tabs rail measures its direct children by index.
                    .when(active, |d| {
                        self.orb_region(d.relative(), "history-sections")
                    })
                    .id(("history-tab", i))
                    .h(px(32.))
                    .px(px(if wide { 16. } else { 11. }))
                    .aria_label(label)
                    .child(bold(label, 13., if active { brand(p) } else { muted(p) })),
                cx.listener(move |s, _, w, cx| s.run_tab(i, w, cx)),
            )
        }
        let choices = runs
            .iter()
            .enumerate()
            .rev()
            .map(|(i, r)| Choice::new(run_name(r, i), i == self.history.index, i))
            .collect();
        let pick = Picker::new(
            "history-run",
            "运行",
            choices,
            cx.listener(|s, i: &usize, w, cx| {
                s.history.index = *i;
                s.run_tab(if s.history.tab == 4 { 3 } else { s.history.tab }, w, cx)
            }),
        )
        .style(PickerStyle::End);
        let actions = row()
            .gap(px(8.))
            .child(self.coach_frame("history-run", row().child(pick), p))
            .child(
                mini("run-details", Icon::Info, "运行信息与参数快照", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.run_detail(w, cx))),
            )
            .child(
                mini("history-export", Icon::FileDown, "导出所选运行", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.export_history(w, cx))),
            )
            .when(self.has_voice(true), |d| {
                d.child(self.voice_results(true, p, cx))
            })
            .when(runs.len() > 1, |d| {
                d.child(overview::tutorial::probe(
                    "compare",
                    button("compare", Icon::GitCompare, "对比", false, cx)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.compare_form(w, cx))),
                ))
            });
        let actions = self.orb_region(actions.relative(), "history-selector");
        let bar = if wide {
            row().gap(px(8.)).child(tabs).child(gap()).child(actions)
        } else {
            col()
                .gap(px(5.))
                .child(tabs)
                .child(row().justify_end().child(actions))
        }
        .flex_shrink_0();
        if tab == 5 {
            return col()
                .flex_1()
                .min_h_0()
                .p(px(if wide { 19. } else { 13. }))
                .gap(px(13.))
                .child(bar)
                .child(self.execution_plan(run, p, cx));
        }
        let hint = match tab {
            0 => "双击检查节点",
            1 => "双击查看端口与样例",
            2 => "双击查看完整信息",
            3 => "双击预览产物",
            _ => "双击查看记录",
        };
        let tools = row()
            .flex_shrink_0()
            .gap(px(8.))
            .child(self.search_row(p))
            .when(tab == 4, |d| {
                d.child(
                    link("back-artifacts", "返回产物列表", p)
                        .on_click(cx.listener(|s, _, w, cx| s.run_tab(3, w, cx))),
                )
            })
            .when(tab == 4 && self.history.more, |d| {
                d.child(
                    link("full-artifact", "加载全部", p)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.read_artifact(true, w, cx))),
                )
            })
            .when(self.has_panel(), |d| d.child(self.panel_button(p, cx)))
            .when(self.can_profile(), |d| d.child(self.profile_button(p, cx)))
            .when(self.can_trace(), |d| d.child(self.trace_button(p, cx)))
            .when(tab == 0, |d| d.child(attempts()))
            .when(wide || (tab != 0 && tab != 4), |d| d.child(tiny(hint, p)))
            .child(
                mini("activate-history", Icon::ArrowUpRight, "打开所选项", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.activate_row(w, cx))),
            );
        let tools = self.orb_region(tools.relative(), "history-tools");
        let columns = self.run_columns(wide);
        let mut body = col()
            .flex_1()
            .min_h_0()
            .p(px(if wide { 19. } else { 13. }))
            .gap(px(12.))
            .child(bar);
        if self.height >= 612. {
            let issues = rows(&run["errors"]).len() + rows(&run["warnings"]).len();
            let cache = rows(&run["node_runs"])
                .iter()
                .filter(|n| n["cache_hit"] == true)
                .count();
            body = body.child(
                row()
                    .bg(rgb(wash(p)))
                    .px(px(14.))
                    .gap(px(14.))
                    .flex_shrink_0()
                    .h(px(58.))
                    .rounded(px(12.))
                    .child(tag_icon(Icon::Workflow, teal(p), 31.))
                    .child(
                        col()
                            .flex_1()
                            .child(
                                bold(field(run, "workflow_name").to_string(), 14., ink(p))
                                    .truncate(),
                            )
                            .child(tiny(field(run, "run_scope_summary").to_string(), p)),
                    )
                    .child(tiny(format!("{} 个节点", rows(&run["node_runs"]).len()), p))
                    .child(tiny(format!("{cache} 次缓存命中"), p))
                    .child(badge(
                        format!("{issues} 条提醒"),
                        if issues > 0 { p.amber } else { teal(p) },
                    )),
            );
        }
        body.child(tools).child(self.grid_view(columns, p, cx))
    }
    pub(crate) fn attempts_detail(&mut self, v: &Value, w: &mut Window, cx: &mut Context<Self>) {
        let success = v["latest_success"].as_str().unwrap_or("暂无");
        let message = if let Some(n) = v["available"].as_u64() {
            format!(
                "本项目有 {n} 个表格检查点通过存储校验。修正错误后用增量运行，输入和设置仍匹配的步骤可复用。"
            )
        } else {
            "暂时无法检查缓存。原有成果仍可查看。".into()
        };
        let mut fields = vec![
            Item::note("上次完整成功", success),
            Item::note("恢复运行", message),
            Item::note(
                "本机记录",
                format!(
                    "按时间倒序显示最近 {} 次尝试。失败、取消或中断不会覆盖已提交的产物。",
                    v["limit"]
                ),
            ),
        ];
        for record in rows(&v["records"]) {
            let status = match field(record, "state") {
                "completed" => "已完成",
                "partial" => "部分完成",
                "cancelled" => "已取消",
                "failed" => "失败",
                _ => "未提交",
            };
            let mut info = format!("{} · {}", field(record, "run"), field(record, "scope"));
            if let Some(n) = record["checkpoints"].as_u64() {
                info.push_str(&format!(" · 保留 {n} 个检查点"));
            }
            let node = field(record, "node");
            if !node.is_empty() {
                info.push_str(&format!("\n节点 {node}"));
            }
            info.push_str(&format!("\n{}", field(record, "reason")));
            fields.push(Item::note(
                &format!("{status} · {}", timestamp(field(record, "started"))),
                info,
            ));
        }
        if rows(&v["records"]).is_empty() {
            fields.push(Item::note("暂无尝试", "新运行会在这里留下记录。"));
        }
        self.show(Form::new("尝试记录与检查点", fields), w, cx);
    }

    pub(crate) fn run_detail(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self
            .project()
            .and_then(|pr| pr.run_history.get(self.history.index))
        else {
            return;
        };
        let mut fields = vec![
            Item::fact(FieldRole::RunId, "运行编号", field(r, "run_id")),
            Item::fact(
                FieldRole::RunScope,
                "执行范围",
                field(r, "run_scope_summary"),
            ),
            Item::note(
                "起止时间",
                format!("{}\n{}", field(r, "started_at"), field(r, "ended_at")),
            ),
            Item::fact(
                FieldRole::WorkflowVersion,
                "工作流版本",
                string(&r["workflow_hash"]),
            ),
            Item::fact(
                FieldRole::DictionaryVersion,
                "词表版本",
                string(&r["dictionary_version"]),
            ),
        ];
        inspector::resume_notes(&mut fields, r);
        if let Some(digest) = r["execution_plan"]["dictionary_hash"].as_str() {
            fields.push(Item::fact(
                FieldRole::DictionaryVersion,
                "词表内容校验值 · SHA-256",
                digest,
            ));
        }
        let trace = &r["execution_plan"];
        if let Some(request) = trace["request_path"].as_str() {
            fields.push(Item::fact(FieldRole::RequestFile, "独立复算文件",format!("{request}\n包含本次语料和启用的规则，可用 TextFlow Compute 复算。分享前请检查原文与词表内容。")));
        }
        if let Some(times) = plan::timings(trace) {
            fields.push(Item::fact(FieldRole::Timings, "分阶段耗时", times));
        }
        for (k, label) in [
            ("warnings", "提醒"),
            ("errors", "错误"),
            ("dirty_node_ids", "变更节点"),
            ("incremental_scope", "增量范围"),
        ] {
            if !r[k].is_null() && r[k] != json!([]) {
                fields.push(Item::note(label, pretty(&r[k])))
            }
        }
        let snapshot = self.ws.active_summary().and_then(|s| {
            let dir = s.path.canonicalize().ok()?;
            let path = dir
                .join(field(r, "params_snapshot_path"))
                .canonicalize()
                .ok()?;
            (path.starts_with(&dir)
                && path.extension()?.eq_ignore_ascii_case("json")
                && path.is_file())
            .then_some(path)
        });
        let mut form = Form::new("运行信息", fields).with_role(forms::FormRole::RunDetails);
        if let Some(path) = snapshot {
            form.fields.push(Item::fact(
                FieldRole::Parameters,
                "参数快照",
                path.display().to_string(),
            ));
            form = form.commit("定位参数文件", move |_, _, _, cx| {
                cx.reveal_path(&path);
                Ok(())
            });
        }
        self.show(form, w, cx);
    }
    fn show_node_detail(
        &mut self,
        index: usize,
        review: inspector::Review,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self
            .project()
            .and_then(|pr| pr.run_history.get(self.history.index))
        else {
            return;
        };
        let Some(n) = rows(&r["node_runs"]).get(index) else {
            return;
        };
        let mut fields = inspector::record(r, n, review);
        fields.extend([
            Item::note(
                "执行情况",
                format!(
                    "{}  ·  {} ms  ·  {}\n{}",
                    results::status(field(n, "status")),
                    display(&n["duration_ms"]),
                    if n["cache_hit"] == true {
                        "读取缓存"
                    } else {
                        "本次执行"
                    },
                    field(n, "output_summary")
                ),
            ),
            Item::note("节点编号", field(n, "node_id")),
        ]);
        if let Some(stage) = plan::stage(n) {
            fields.push(Item::note(
                "计时范围",
                format!("显示整个{stage}阶段的用时，同一阶段的节点共享这段时间。"),
            ));
        }
        if let Some(group) = n["fusion_group"].as_u64() {
            fields.push(Item::note(
                "执行方式",
                format!("Rust 统计融合组 {group} · 多个节点共享输入扫描"),
            ));
        }
        if let Some(method) = n
            .get("algorithm")
            .or_else(|| r["execution_plan"]["algorithms"].get(field(n, "node_id")))
        {
            fields.push(Item::note("计算方法", plan::algorithm(method)));
        }
        if let Some(details) = plan::details(&r["execution_plan"], n) {
            fields.push(Item::note("计算详情", details));
        }
        if let Some(ports) = n["output_previews"].as_object() {
            for (name, v) in ports {
                fields.push(Item::note(
                    &format!(
                        "输出 {name} · 共 {} 条 · 预览 {} 条",
                        v["row_count"],
                        rows(&v["rows"]).len()
                    ),
                    clip(&pretty(v), 4800),
                ))
            }
        } else if !n["sample_outputs"].is_null() {
            fields.push(Item::note("输出样例", pretty(&n["sample_outputs"])))
        }
        for key in ["error", "message", "cache_key"] {
            if !n[key].is_null() {
                fields.push(Item::note(results::column_name(key), string(&n[key])))
            }
        }
        let choices = inspector::artifacts(self, r, n);
        let first = choices.first().map(|(id, _)| id.clone());
        if choices.len() > 1 {
            fields.insert(
                1,
                Item::pick(
                    "port_artifact",
                    "选择要预览的输入或输出",
                    choices[0].0.clone(),
                    choices,
                )
                .expandable(),
            );
        }
        let mut form = Form::new(format!("{} · 执行记录", field(n, "label")), fields)
            .detail(run_name(r, self.history.index));
        if let Some(default) = first {
            form = form.commit("预览产物", move |s, v, w, cx| {
                let id = v["port_artifact"].as_str().unwrap_or(&default).to_owned();
                s.history.artifact_id = id.clone();
                s.send(
                    Op::LoadArtifactPreview,
                    json!({"artifact_id":id,"limit":60}),
                    w,
                    cx,
                );
                Ok(())
            })
        }
        self.show(form, w, cx)
    }
    pub fn read_artifact(&mut self, full: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !full {
            let active = self.selected();
            let Some(r) = active.as_deref() else {
                return;
            };
            self.history.artifact_id = string(&r["artifact_id"]);
        }
        self.send(
            if full {
                Op::LoadArtifactPayload
            } else {
                Op::LoadArtifactPreview
            },
            json!({"artifact_id":self.history.artifact_id,"limit":60}),
            w,
            cx,
        )
    }

    pub fn artifact_detail(
        &mut self,
        mut v: Value,
        op: Op,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let preview = op == Op::LoadArtifactPreview;
        self.history.more =
            preview && v["row_count"].as_u64().unwrap_or(0) > rows(&v["rows"]).len() as u64;
        if preview {
            self.history.artifact_id = string(&v["artifact_id"]);
            v = v["rows"].take();
        }
        if !v.is_array() {
            v = Value::Array(vec![v]);
        }
        for row in v.as_array_mut().unwrap() {
            if !row.is_object() {
                *row = json!({"value":row.take()})
            }
        }
        self.history.artifact = v.into();
        self.history.tab = 4;
        self.go(Page::History, w, cx)
    }

    pub fn compare_form(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.compare_form_at(self.history.index, w, cx)
    }

    pub(crate) fn compare_form_at(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.project() else { return };
        let list = &p.run_history;
        if list.len() < 2 || index >= list.len() {
            return;
        }
        let other = index.checked_sub(1).unwrap_or(1);
        let mut pair = [other, index];
        pair.sort();
        let choices = list
            .iter()
            .enumerate()
            .rev()
            .map(|(i, r)| (string(&r["run_id"]), run_name(r, i)))
            .collect::<Vec<_>>();
        let mut fields = vec![
            Item::pick(
                "left_run_id",
                "基准",
                field(&list[pair[0]], "run_id"),
                choices.clone(),
            ),
            Item::pick(
                "right_run_id",
                "对照",
                field(&list[pair[1]], "run_id"),
                choices,
            ),
            Item::line("top_k", "词频和关键词榜比较前几项（1–100）", "25").required(),
            Item::line("term", "核对词项（可选）", "")
                .hint("留空时，核对对照表中排名最靠前的共有词。"),
        ];
        let (left_run, right_run) = (&list[pair[0]], &list[pair[1]]);
        for (picker, base, label, hint) in [
            (
                "frequency_instance",
                "frequency_table",
                "词频表实例",
                "多轮有多个词频统计节点时，按生产节点在两轮读取各自归档。",
            ),
            (
                "keyword_instance",
                "keyword_result",
                "项目关键词榜实例",
                "多轮有多个关键词提取节点时，按生产节点在两轮读取各自归档。",
            ),
        ] {
            let options = comparison::instance_choices(left_run, right_run, base);
            if !options.is_empty() {
                fields.push(Item::pick(picker, label, "", options).hint(hint));
            }
        }
        self.show(
            Form::new("对比两次运行", fields)
            .detail("按基准 → 对照比较。关键词只看项目榜。同类节点有多个实例时可按节点选择，未选择时优先按生产节点对应。两轮都做了主题建模时，自动对齐主题并核对年度篇数。")
            .with_role(forms::FormRole::CompareRuns)
            .commit("对比", |s, mut v, w, cx| {
                for (picker, family) in [
                    ("frequency_instance", "frequency"),
                    ("keyword_instance", "keyword"),
                ] {
                    let selected = field(&v, picker).trim().to_owned();
                    if let Some(values) = v.as_object_mut() {
                        values.remove(picker);
                        if !selected.is_empty() {
                            values.insert(format!("left_{family}"), selected.clone().into());
                            values.insert(format!("right_{family}"), selected.into());
                        }
                    }
                }
                let k = field(&v, "top_k")
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|k| (1..=100).contains(k))
                    .ok_or_else(|| anyhow::anyhow!("比较范围应为 1 至 100 项"))?;
                v["top_k"] = k.into();
                anyhow::ensure!(
                    v["left_run_id"] != v["right_run_id"],
                    "请选择两次不同的运行"
                );
                s.send(Op::CompareRuns, v, w, cx);
                Ok(())
            }),
            w,
            cx,
        );
    }
    pub fn compare_detail(&mut self, v: Value, w: &mut Window, cx: &mut Context<Self>) {
        let mut fields = comparison::fields(&self.ws, &v);
        let identities = Item::note(
            "运行编号 · 基准 → 对照",
            format!(
                "{}\n{}",
                field(&v, "left_run_id"),
                field(&v, "right_run_id")
            ),
        );
        let formats = |r: &Value| {
            format!(
                "{} → {}    ({:+})",
                r["left"],
                r["right"],
                r["delta"].as_i64().unwrap_or(0)
            )
        };
        let summary = [
            ("processed_document_count", "处理文档"),
            ("artifact_count", "产物"),
            ("warning_count", "提醒"),
            ("error_count", "错误"),
        ]
        .into_iter()
        .map(|(key, name)| format!("{name}    {}", formats(&v["metrics"][key])))
        .collect::<Vec<_>>()
        .join("\n");
        fields.push(Item::note("执行统计", summary));
        let profile = &v["runtime_profile_diff"]["workflow_hash"];
        fields.push(Item::note(
            "流程配置",
            if profile["left"] == profile["right"] {
                "流程版本相同"
            } else {
                "流程版本有变化"
            },
        ));
        Self::search_comparison(&mut fields, &v["search_comparison"]);
        fields.push(identities);
        self.show(
            Form::new("运行对比", fields).with_role(forms::FormRole::RunComparison),
            w,
            cx,
        );
        self.explain_run_comparison(&v, w, cx);
    }
}
fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{history_columns, run_name};
    use serde_json::json;
    #[test]
    fn history_gives_each_variant_its_own_label() {
        assert!(run_name(&json!({"variant_label":"对照"}), 1).starts_with("#2 · 对照"));
        assert!(history_columns(1, true).iter().any(|c| c.0 == "cache_hit"));
    }
}
