//! Route completed commands after the workspace and foreground state settle.
//! A handler may start the next command, including the run paired with a save.
use super::*;

impl Studio {
    pub(super) fn apply_reply(
        &mut self,
        op: Op,
        reply: Reply,
        continuation: Option<RunRequest>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let v = reply.value;
        // A copy of a project may contain the same run IDs. Discard a stale
        // response before opening the dialog or notifying any of the guides.
        if op == Op::CompareRuns && (self.pid().is_empty() || v["project_id"] != self.pid()) {
            self.notice
                .attention("无法确认对比结果属于当前项目。请在「运行记录」重新选择两次运行。");
            return;
        }
        self.coach_observe(op, &v);
        if matches!(op, Op::ExportProject | Op::CompareRuns) {
            self.practice_store_receipt(cx);
        }
        match op {
            Op::LoadWorkspace => {}
            op if op.manages_models() => self.model_reply(op, v),
            Op::InspectPlugin => self.plugin_info(v, w, cx),
            Op::InstallPlugin => self.notice.done("插件已启用，可在工作流中添加"),
            Op::SetPluginEnabled => self.notice.done(if v["enabled"] == true {
                "插件已启用"
            } else {
                "插件已停用，使用该插件的流程需重新启用后运行"
            }),
            Op::ListReviewTasks if v["classification_view"].is_string() => {
                self.review_reply(v, w, cx)
            }
            Op::CreateReviewTask if v["classification_queue"] == true => {
                self.review_queue_reply(&v, w, cx)
            }
            Op::CreateReviewTask | Op::ResolveReviewTask
                if textflow_core::semantic::classification_column(field(
                    &v["task"],
                    "review_type",
                ))
                .is_some() =>
            {
                self.notice
                    .done("人工核定已单独保存。可在复核队列查看记录或导出复核表。");
            }
            Op::CreateReviewTask => {
                self.history.open_only = false;
                self.go(Page::Reviews, w, cx);
                self.grid.items.selected = self.grid.items.visible.last().copied();
                self.grid.scroll.scroll_to_item(
                    self.grid.items.visible.len().saturating_sub(1),
                    ScrollStrategy::Nearest,
                );
                self.notice.done("已加入复核队列");
            }
            Op::ResolveReviewTask => {
                self.dict.loaded = Default::default();
                self.notice
                    .done(if v["task"]["resolution"]["decision"] == "reject" {
                        "已记录，未采纳建议"
                    } else {
                        "已应用修改并保存记录"
                    });
            }
            Op::SaveExperimentSpec => {
                self.go(Page::Experiments, w, cx);
                if let Some(index) = self
                    .data()
                    .iter()
                    .position(|e| e["experiment_id"] == v["experiment"]["experiment_id"])
                {
                    self.grid.items.selected = Some(index);
                    self.grid
                        .scroll
                        .scroll_to_item(index, ScrollStrategy::Nearest);
                }
                self.notice.done("已保存实验方案");
            }
            Op::OpenProject
            | Op::CreateProject
            | Op::CreateProjectFromTemplate
            | Op::DuplicateProject
            | Op::ImportProjectPackage => {
                if self.ws.corpus.is_empty() {
                    self.go(Page::Corpus, w, cx)
                } else {
                    self.go(Page::Overview, w, cx)
                }
                if v["migration"].is_object() {
                    self.migration_report(&v["migration"], w, cx);
                }
            }
            Op::DeleteProject => self.go(Page::Projects, w, cx),
            Op::ListComponentVersions | Op::LoadComponentVersion | Op::SaveComponentVersion => {
                if let Err(err) = self.component_reply(op, v, w, cx) {
                    self.notice.attention(format!("{err:#}"));
                }
            }
            Op::ListProjectTemplates => self.template_form(v, w, cx),
            Op::ListImportTemplates => self.import_template_form(v, w, cx),
            Op::ListRunAttempts => self.attempts_detail(&v, w, cx),
            Op::ProfileArtifact => self.profile_detail(v, w, cx),
            Op::PreviewPanel => {
                if let Some(image) = reply.panel {
                    self.show_panel(v, *image, w, cx)
                }
            }
            Op::TraceEvidence => self.trace_detail(v, w, cx),
            Op::PinEvidence => {
                self.notice.done(format!(
                    "已固定 {} 行，可在「数据表输入」中复用",
                    v["source"]["row_count"]
                ));
            }
            Op::InspectTableSource => self.table_source_preview(v, w, cx),
            Op::StoreTableSource => self.table_source_ready(v),
            Op::InspectSources => {
                self.import.stale = false;
                self.import.file = self
                    .import
                    .file
                    .min(rows(&v["samples"]).len().saturating_sub(1));
                self.import.preview = v;
                if !self.import.active
                    && let Some(i) = self.import.blocked_file()
                {
                    self.import.select_file(i);
                }
                reset(&self.aux);
                self.import.active = true;
                self.go(Page::Corpus, w, cx);
            }
            Op::ImportProjectFiles => {
                if v["imported_documents"] == 0 {
                    self.notice
                        .attention("没有记录入库，请在预览里检查正文列和去重方式。");
                } else {
                    self.import = Default::default();
                    // The corpus already displays the counts and a link to
                    // skipped or renamed rows. A toast covers the first text
                    // the user needs to verify on a short display.
                    self.last_import = Some(v);
                }
                self.go(Page::Corpus, w, cx);
            }
            Op::DeleteCorpusView => {
                self.import.scope = corpus::Scope::All;
                self.clear_query(w, cx);
                self.notice.done("视图已移除");
            }
            Op::QuickAnalyze => self.show_quick(v, w, cx),
            Op::CompareCounts => {
                if let Some(table) = reply.packed {
                    self.show_counts(v, table, w, cx)
                }
            }
            Op::Concordance => {
                if let Some(data) = reply.concordance {
                    self.receive_evidence(data, w, cx);
                }
            }
            Op::LoadQuickTable | Op::LoadResult => {
                let mut res = v;
                if res["key"] == self.analysis.key
                    && (op == Op::LoadQuickTable) == self.analysis.quick.is_some()
                {
                    self.analysis.full = Some(match reply.packed {
                        Some(table) => results::Complete::from_packed(table),
                        None => res["rows"].take().into(),
                    });
                    self.rebuild_grid(cx);
                    self.notice.done("已加载完整结果表");
                }
            }
            Op::LoadTable => {
                self.dict.loaded = v.into();
                self.rebuild_grid(cx);
            }
            Op::EditTable | Op::ImportDictionarySheet => {
                if let Some(id) = v["table_id"].as_str() {
                    self.dict.table = id.to_owned();
                }
                self.notice.done("词表已更新");
                self.dict.loaded = Default::default();
                if self.page == Page::Dictionary {
                    self.load_sheet(w, cx)
                }
            }
            Op::RunWorkflow | Op::RunExperimentMatrix => {
                self.dict.loaded = Default::default();
                if v["status"] == "partial" {
                    self.notice.attention(
                        "部分完成。可用结果已保存，请在运行详情核对失败步骤和待确认报告。",
                    );
                } else if v["targeted"] == true {
                    self.notice.done("局部运行完成，未运行其他分支或导出文件");
                } else {
                    self.notice.done("运行完成，结果已保存");
                }
                if op == Op::RunWorkflow {
                    if v["targeted"] == true {
                        if let Some(key) = self.project().and_then(|pr| {
                            let r = pr.latest()?;
                            rows(&r["target_scope"]["outputs"])
                                .iter()
                                .filter_map(|target| target["result_key"].as_str())
                                .find(|&key| pr.result_counts.contains_key(key))
                                .map(str::to_owned)
                        }) {
                            self.analysis.key = key;
                            self.analysis.chart = true;
                        }
                    } else {
                        self.focus_classifier_output();
                    }
                }
                self.go(Page::Results, w, cx);
            }
            Op::ExportQuick | Op::ExportProject | Op::ExportConcordance | Op::ExportCounts => {
                self.export = Some(v);
                self.export_detail(w, cx)
            }
            Op::SaveProject => {
                if let Some(request) = continuation {
                    if request.matches_saved(self.pid(), &self.graph.draft) && !self.graph.dirty {
                        self.send(Op::RunWorkflow, request.payload, w, cx);
                    } else {
                        self.notice
                            .attention("保存后项目或工作流已更改，请核对当前流程后再运行。");
                    }
                } else {
                    self.notice.done("已保存");
                }
            }
            Op::LoadArtifactPreview | Op::LoadArtifactPayload => {
                if let Some(table) = reply.packed {
                    self.history.more = false;
                    self.history.artifact = results::Complete::from_packed(table);
                    self.history.tab = 4;
                    self.go(Page::History, w, cx);
                } else {
                    self.artifact_detail(v, op, w, cx)
                }
            }
            Op::CompareRuns => self.compare_detail(v, w, cx),
            Op::ExportProjectBackup | Op::ExportDictionarySheet => self.show(
                Form::new("导出完成", vec![Item::note("保存位置", field(&v, "path"))]),
                w,
                cx,
            ),
            _ => {
                self.notice.done("已保存");
            }
        }
        if self.busy.is_none()
            && self.page == Page::Dictionary
            && op != Op::LoadTable
            && self.dict.loaded["id"] != self.dict.table
            && !self.dict.table.is_empty()
        {
            self.load_sheet(w, cx)
        }
        self.coach_witness(Some(op));
        self.coach_settle(w, cx);
    }
}
