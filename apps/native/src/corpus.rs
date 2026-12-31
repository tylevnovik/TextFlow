use super::*;
mod scope;
pub(super) use scope::{Scope, label as field_label};
#[derive(Default)]
pub struct Import {
    pub active: bool,
    pub preview: Value,
    pub template: Value,
    pub file_templates: Vec<Value>,
    pub paths: Vec<PathBuf>,
    pub readers: Vec<Value>,
    pub stale: bool,
    pub scope: Scope,
    pub file: usize,
}
impl Import {
    pub(super) fn discard(&mut self) {
        *self = Self {
            scope: std::mem::take(&mut self.scope),
            ..Default::default()
        };
    }
}
impl Studio {
    pub(crate) fn document_info(&mut self, doc: &Value, w: &mut Window, cx: &mut Context<Self>) {
        self.show(
            Self::details_form("文档信息", doc).with_role(forms::FormRole::DocumentDetails),
            w,
            cx,
        )
    }

    pub fn jump_to_scope(&mut self, scope: Scope, w: &mut Window, cx: &mut Context<Self>) {
        if self.import.active {
            self.pick_corpus(w, cx);
            return;
        }
        self.import.scope = scope;
        self.go(Page::Corpus, w, cx)
    }
    pub fn pick_corpus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.import.active {
            self.go(Page::Corpus, w, cx);
            self.notice
                .attention("请先确认导入或点「返回语料库」取消预览");
            return;
        }
        let project = self.pid().to_owned();
        self.choose_files(
            files::Kind::Corpus,
            move |s, paths, w, cx| {
                if project == s.pid() {
                    s.preview_files(paths, w, cx);
                } else {
                    s.notice.attention("项目已切换，请重新选择文件");
                }
            },
            w,
            cx,
        )
    }
    /// The drop zone owns a border and the element IDs of the page below it.
    /// Its lifetime follows the document, not transient input availability.
    pub(super) fn has_file_drop_zone(&self) -> bool {
        self.ready
            && matches!(self.page, Page::Overview | Page::Corpus)
            && self.project().is_some()
            && !self.import.active
    }
    pub fn accepts_files(&self) -> bool {
        self.has_file_drop_zone()
            && self.files.is_none()
            && self.monitor.panel.is_none()
            && self.editor.is_none()
            && self.find.is_none()
            && self.guide.is_none()
            && !self.confirm.active()
            && self.busy.is_none()
    }
    pub fn dropped_files(
        &mut self,
        content: &gpui_liquid_glass::DropContent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_files() {
            return;
        }
        if let gpui_liquid_glass::DropContent::Paths(paths) = content {
            self.preview_files(paths.paths().to_vec(), w, cx);
        }
    }
    fn preview_files(&mut self, paths: Vec<PathBuf>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(pr) = self.project() else { return };
        if let Err(error) = self.preview_sources(paths, pr.import_template.clone(), w, cx) {
            self.notice.attention(error.to_string());
            cx.notify();
        }
    }
    pub(crate) fn preview_sources(
        &mut self,
        paths: Vec<PathBuf>,
        template: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        if self.busy.is_some()
            || self.editor.is_some()
            || self.confirm.active()
            || self.import.active
        {
            anyhow::bail!("请完成当前操作后再导入");
        }
        textflow_core::ingest::validate_sources(&paths)?;
        self.import = Import {
            paths,
            template,
            scope: self.import.scope.clone(),
            ..Default::default()
        };
        self.inspect(w, cx);
        Ok(())
    }
}
use anyhow::ensure;
use shell::Confirm;
impl Studio {
    pub fn edit_document(&mut self, index: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        let doc = index
            .and_then(|i| self.ws.corpus.get(i))
            .cloned()
            .unwrap_or(Value::Null);
        let mut fields = vec![
            Item::line("title", "标题", string(&doc["title"])).required(),
            Item::line("raw_text", "正文", string(&doc["raw_text"]))
                .multi(188.)
                .required(),
            Item::line("year", "年份", string(&doc["year"])),
        ];
        for key in [
            "author",
            "institution",
            "source",
            "keyword_field",
            "category_or_tag",
            "country_or_region",
            "language",
        ] {
            fields.push(Item::line(
                key,
                results::column_name(key),
                string(&doc[key]),
            ));
        }
        if index.is_some() {
            fields.push(Item::note("文档编号", string(&doc["doc_id"])))
        }
        self.show(
            Form::new(
                if index.is_some() {
                    "编辑文档"
                } else {
                    "新建文档"
                },
                fields,
            )
            .detail("保存正文或元数据后需要重新运行工作流。")
            .with_role(forms::FormRole::DocumentEditor)
            .commit("保存文档", move |s, mut v, w, cx| {
                let raw = field(&v, "year").trim().to_owned();
                v["year"] = match table::year_value(&Value::String(raw)) {
                    table::YearValue::Empty => Value::Null,
                    table::YearValue::Year(year) => json!(year),
                    table::YearValue::Unrecognized => {
                        anyhow::bail!("年份应为 1 至 9999 的年份、2024.0 形式的数值或标准日期")
                    }
                };
                if !doc.is_null() {
                    v["doc_id"] = doc["doc_id"].clone();
                }
                s.send(Op::UpdateCorpusDocument, json!({"document":v}), w, cx);
                Ok(())
            }),
            w,
            cx,
        );
    }

    pub(crate) fn remove_document(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(doc) = self.selected().as_deref() {
            self.ask(
                Question::new(
                    "删除这篇文档？",
                    format!(
                        "「{}」将从项目语料中移除。已保存的历史结果不会自动更新。",
                        clip(field(doc, "title"), 60)
                    ),
                    "删除",
                )
                .destructive(),
                Confirm::Submit(Op::DeleteCorpusDocument, json!({"doc_id":doc["doc_id"]})),
                w,
                cx,
            )
        }
    }
    pub(crate) fn workflow_scope(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.grid.job.is_some() || self.grid.items.visible.is_empty() {
            self.notice
                .attention("请先等待筛选完成，并确认列表中有文档");
            cx.notify();
            return;
        }
        let ws = self.ws.clone();
        let visible = self.grid.items.visible.clone();
        let filtered = visible.len() != ws.corpus.len()
            || !self.query.trim().is_empty()
            || self.import.scope != Scope::All;
        let sample = visible
            .iter()
            .take(3)
            .map(|&i| {
                let d = &ws.corpus[i];
                format!(
                    "{}    {}",
                    clip(field(d, "doc_id"), 20),
                    clip(field(d, "title"), 35)
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let name = clip(&self.graph.draft.name, 32);
        let create = !self
            .graph
            .draft
            .nodes
            .iter()
            .any(|n| n.node_type == "corpus_input");
        if !create && let Err(error) = self.graph.draft.corpus_scope_edit(None) {
            self.notice.attention(format!("{error:#}"));
            cx.notify();
            return;
        }
        let action = if create {
            "添加语料输入并应用"
        } else {
            "应用到草稿"
        };
        let detail = if create {
            format!(
                "「{name}」还没有语料输入。将添加一个语料输入节点并设置范围，可按 Ctrl+Z 一次撤销。"
            )
        } else {
            format!("仅修改「{name}」的语料输入草稿。可按 Ctrl+Z 撤销，保存或运行后写入项目。")
        };
        let fields=vec![
            Item::note(&format!("当前列表   ·   {} / {} 篇",count(visible.len()),count(ws.corpus.len())),sample),
            Item::pick("range","语料输入",if filtered{"fixed"}else{"all"},vec![
                ("fixed".into(),format!("固定当前 {} 篇",count(visible.len()))),
                ("all".into(),format!("全部文档（现有 {} 篇）",count(ws.corpus.len())))
            ]).hint("固定范围按文档编号保存，后续导入不自动加入。全部文档会随项目更新，按项目顺序读取。"),
            Item::flag("ordered","固定范围时保留当前列表顺序",self.grid.items.sort.is_some())
                .hint("关闭时按项目顺序读取。")
        ];
        self.show(
            Form::new("设置工作流输入", fields)
                .with_role(forms::FormRole::WorkflowInput)
                .detail(detail)
                .show_fields_when(|items, key| {
                    key != "ordered" || items.iter().any(|f| f.key == "range" && f.value == "fixed")
                })
                .commit(action, move |s, v, w, cx| {
                    ensure!(
                        std::sync::Arc::ptr_eq(&s.ws, &ws) && s.busy.is_none(),
                        "项目已经更新，请重新选择"
                    );
                    let ids = (v["range"] == "fixed").then(|| {
                        visible
                            .iter()
                            .map(|&i| field(&ws.corpus[i], "doc_id").to_owned())
                            .collect::<Vec<_>>()
                    });
                    let message = if ids.is_some() {
                        format!(
                            "输入范围已固定为 {} 篇，按 Ctrl+K 检查",
                            count(visible.len())
                        )
                    } else {
                        "输入范围为项目全部文档，按 Ctrl+K 检查".to_owned()
                    };
                    s.graph.select_documents(&ws, ids, v["ordered"] == true)?;
                    s.go(Page::Workflow, w, cx);
                    s.notice.done(message);
                    Ok(())
                }),
            w,
            cx,
        );
    }
    pub(crate) fn request_delete_view(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.import.scope.view() else {
            return;
        };
        self.ask(
            Question::new(
                "删除当前视图？",
                "只会移除本视图的筛选条件，文档全部保留。",
                "删除视图",
            )
            .destructive(),
            Confirm::Submit(Op::DeleteCorpusView, json!({"view_id":id})),
            w,
            cx,
        );
    }

    pub(crate) fn view_form(&mut self, edit: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.grid.job.is_some() || self.busy.is_some() {
            self.notice.attention("请先等待文档列表更新完成");
            cx.notify();
            return;
        }
        let old = self
            .project()
            .and_then(|p| {
                p.corpus_views
                    .iter()
                    .find(|v| v["id"].as_str() == self.import.scope.view())
            })
            .cloned()
            .unwrap_or_default();
        let selected = self.grid.items.visible.len();
        self.show(
            Form::new(
                if edit {
                    "编辑语料视图"
                } else {
                    "保存语料视图"
                },
                vec![
                    Item::line(
                        "name",
                        "视图名称",
                        if edit {
                            string(&old["name"])
                        } else {
                            String::new()
                        },
                    )
                    .required(),
                    Item::flag(
                        "current",
                        format!("使用当前筛选的 {selected} 篇文档").as_str(),
                        !edit,
                    )
                    .hint("勾选后固定文档范围；不勾选时沿用原视图范围或按全部语料动态匹配。"),
                    Item::line("year", "年份", string(&old["filter_spec"]["year"])),
                    Item::line(
                        "institution",
                        "机构包含",
                        string(&old["filter_spec"]["institution"]["values"][0]),
                    ),
                    Item::line(
                        "title",
                        "标题包含",
                        string(&old["filter_spec"]["title"]["values"][0]),
                    ),
                ],
            )
            .commit("保存视图", move |s, v, w, cx| {
                let mut view = if edit {
                    old.clone()
                } else {
                    json!({"filter_spec":{}})
                };
                view["name"] = v["name"].clone();
                if v["current"] == true {
                    ensure!(selected > 0, "当前没有符合条件的文档");
                    view["doc_ids"] = json!(
                        s.grid
                            .items
                            .visible
                            .iter()
                            .map(|i| &s.ws.corpus[*i]["doc_id"])
                            .collect::<Vec<_>>()
                    );
                }
                for key in ["year", "institution", "title"] {
                    let val = field(&v, key).trim();
                    if val.is_empty() {
                        if let Some(f) = view["filter_spec"].as_object_mut() {
                            f.remove(key);
                        }
                    } else if key == "year" {
                        view["filter_spec"][key] = json!(val);
                    } else {
                        view["filter_spec"][key] = json!({"operator":"contains","values":[val]});
                    }
                }
                s.send(
                    if edit {
                        Op::UpdateCorpusView
                    } else {
                        Op::CreateCorpusView
                    },
                    json!({"view":view}),
                    w,
                    cx,
                );
                Ok(())
            }),
            w,
            cx,
        )
    }

    pub(super) fn sources(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(pr) = self.project() else { return };
        let mut fields = pr
            .source_files
            .iter()
            .map(|f| {
                Item::note(
                    field(f, "name"),
                    format!(
                        "{} 篇文档 · {} · {}\n{}{}{}",
                        string(&f["row_count"]),
                        field(f, "source_type").to_uppercase(),
                        timestamp(field(f, "imported_at")),
                        field(f, "relative_path"),
                        ingest::source_detail(f),
                        ingest::source_summary(f)
                    ),
                )
            })
            .collect::<Vec<_>>();
        for resource in &pr.corpus_resources {
            fields.push(Item::note(
                field(resource, "name"),
                format!(
                    "{} 个来源文件\n资源编号  {}",
                    rows(&resource["source_files"]).len(),
                    field(resource, "id")
                ),
            ));
        }
        if fields.is_empty() {
            fields.push(Item::note(
                "暂无来源文件",
                "可直接新建文档，也可从本地文件导入。",
            ))
        }
        let receipt = Self::import_receipt(Form::new("语料资源", fields), &pr.source_files);
        self.show(receipt, w, cx);
    }

    fn import_receipt(form: Form, sources: &[Value]) -> Form {
        if !sources.iter().any(|s| s["decision_log"].is_string()) {
            return form;
        }
        // The directory is fixed relative to the open project. Never use
        // arbitrary paths from an imported package as a shell destination.
        form.commit("打开记录文件夹", |s, _, _, cx| {
            let Some(project) = s.ws.recent_projects.iter().find(|p| p.id == s.pid()) else {
                anyhow::bail!("请重新打开项目后再查看记录")
            };
            let dir = project.path.join("metadata");
            ensure!(
                dir.is_dir()
                    && dir.canonicalize()?.parent() == Some(project.path.canonicalize()?.as_path()),
                "找不到项目记录文件夹"
            );
            cx.open_with_system(&dir);
            Ok(())
        })
    }

    pub(crate) fn corpus_columns(detail: bool, wide: bool) -> grid::Columns {
        if detail && !wide {
            grid::columns(&[("title", "文档标题", 72.), ("year", "年份", 28.)])
        } else if detail {
            grid::columns(&[
                ("title", "文档标题", 49.),
                ("year", "年份", 16.),
                ("institution", "机构", 35.),
            ])
        } else {
            grid::columns(&[
                ("title", "文档标题", 43.),
                ("year", "年份", 12.),
                ("source", "来源", 18.),
                ("institution", "机构", 27.),
            ])
        }
    }

    pub fn corpus(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(pr) = self.project() else {
            return col();
        };
        let wide = self.panel_width > 800.;
        let active = self.selected();
        let selected = active.as_deref();
        let filter = Picker::new(
            "corpus-view",
            "语料范围",
            self.import.scope.choices(pr, &self.ws.corpus),
            cx.listener(|s, scope: &Scope, w, cx| {
                s.import.scope = scope.clone();
                s.clear_query(w, cx);
                cx.notify();
            }),
        )
        .probe("corpus-view");
        let bar = row()
            .flex_shrink_0()
            .gap(px(7.))
            .child(self.search_row(p))
            .child(self.coach_frame("corpus-view", div().flex_shrink_0().child(filter), p))
            .child(
                mini("save-view", Icon::FolderPlus, "保存为语料视图", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.view_form(false, w, cx))),
            )
            .when(self.import.scope.view().is_some(), |d| {
                d.child(
                    mini("edit-view", Icon::Pencil, "编辑当前视图", p)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.view_form(true, w, cx))),
                )
                .child(
                    mini("delete-view", Icon::Trash, "删除当前视图", p)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.request_delete_view(w, cx))),
                )
            })
            .child(
                mini("show-resources", Icon::Database, "语料资源与来源文件", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.sources(w, cx))),
            )
            .child(
                mini(
                    "toggle-inspector",
                    if self.grid.detail {
                        Icon::PanelRightClose
                    } else {
                        Icon::PanelRightOpen
                    },
                    "切换文档预览",
                    p,
                )
                .guided(self, p)
                .on_click(cx.listener(|s, _, _, cx| {
                    s.grid.detail = !s.grid.detail;
                    cx.notify()
                })),
            );
        let mut body = col()
            .flex_1()
            .p(px(if wide { 20. } else { 13. }))
            .gap(px(12.))
            .when(!self.ws.corpus.is_empty(), |d| {
                d.child(self.orb_region(bar.relative(), "corpus-toolbar"))
            });
        if let Some(last) = self.last_import.as_ref() {
            let n = last["skipped_rows"].as_u64().unwrap_or_default();
            let renamed = last["renamed_rows"].as_u64().unwrap_or_default();
            let suffix = if renamed > 0 {
                format!("，另存编号 {renamed} 条")
            } else {
                String::new()
            };
            body = body.child(
                row()
                    .flex_shrink_0()
                    .bg(rgb(wash(p)))
                    .rounded(px(9.))
                    .px(px(10.))
                    .gap(px(9.))
                    .child(if n > 0 || renamed > 0 {
                        icon(Icon::TriangleAlert, 16., p.amber)
                    } else {
                        icon(Icon::CircleCheck, 16., teal(p))
                    })
                    .child(
                        tiny(
                            format!(
                                "已导入 {} 篇文档，跳过 {n} 行{suffix}",
                                last["imported_documents"]
                            ),
                            p,
                        )
                        .min_w_0()
                        .flex_1(),
                    )
                    .when(n > 0 || renamed > 0, |d| {
                        d.child(
                            link("skipped", "查看原因", p)
                                .guided(self, p)
                                .on_click(cx.listener(|s, _, w, cx| s.skipped(w, cx))),
                        )
                    })
                    .child(
                        mini("close-import", Icon::X, "收起", p).on_click(cx.listener(
                            |s, _, _, cx| {
                                s.last_import = None;
                                cx.notify()
                            },
                        )),
                    ),
            );
        }
        if self.ws.corpus.is_empty() {
            return body
                .child(self.orb_region(self.first_import(p, cx).relative(), "corpus-empty"));
        }
        let detail = self.grid.detail && selected.is_some();
        let cols = Self::corpus_columns(detail, wide);
        let table = self.grid_view(cols, p, cx);
        body = body.child(
            row()
                .flex_1()
                .min_h_0()
                .gap(px(13.))
                .items_stretch()
                .child(self.orb_region(table.relative(), "corpus-table"))
                .when_some(selected.filter(|_| detail), |d, doc| {
                    d.child(self.orb_region(
                        self.document_preview(doc, p, cx).relative(),
                        "corpus-detail",
                    ))
                }),
        );
        body.child(
            row()
                .flex_shrink_0()
                .gap(px(9.))
                .child(tiny(
                    if wide {
                        "双击编辑   ·   ↑ ↓ 切换文档   ·   拖入文件可预览"
                    } else {
                        "双击编辑"
                    },
                    p,
                ))
                .child(gap())
                .when(
                    self.grid.job.is_none()
                        && !self.grid.items.visible.is_empty()
                        && self.busy.is_none(),
                    |d| {
                        d.child(
                            row()
                                .flex_shrink_0()
                                .on_children_prepainted(|_bounds, _, _cx| {
                                    #[cfg(feature = "capture")]
                                    gpui_liquid_glass::capture::record(
                                        "corpus-to-flow",
                                        &_bounds,
                                        _cx,
                                    )
                                })
                                .child(
                                    link("corpus-to-flow", "设为流程输入", p)
                                        .guided(self, p)
                                        .child(icon(Icon::Workflow, 15., brand(p)))
                                        .on_click(
                                            cx.listener(|s, _, w, cx| s.workflow_scope(w, cx)),
                                        ),
                                ),
                        )
                    },
                )
                .when(self.can_trace(), |d| d.child(self.trace_button(p, cx)))
                .when(selected.is_some(), |d| {
                    d.child(
                        link("view-document", "全部字段", p)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| {
                                if let Some(doc) = s.selected().as_deref().cloned() {
                                    s.document_info(&doc, w, cx)
                                }
                            })),
                    )
                    .child(
                        mini("copy-document", Icon::Copy, "复制正文", p)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, _, cx| {
                                if let Some(doc) = s.selected().as_deref() {
                                    s.copy(string(&doc["raw_text"]), cx)
                                }
                            })),
                    )
                    .child(
                        mini("edit-document", Icon::PencilLine, "编辑文档", p)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.edit_document(s.grid.items.selected, w, cx)
                            })),
                    )
                    .child(
                        mini("remove-document", Icon::Trash, "删除文档", p)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| s.remove_document(w, cx))),
                    )
                }),
        )
    }

    fn document_preview(&self, doc: &Value, p: Palette, cx: &Context<Self>) -> Div {
        let title = field(doc, "title").to_owned();
        let raw = field(doc, "raw_text");
        let profile = match field(doc, "source_profile") {
            "generic" => "通用导入".to_owned(),
            "manual" => "手动输入".to_owned(),
            other => other.to_uppercase(),
        };
        let mut body = col()
            .gap(px(12.))
            .p(px(16.))
            .child(bold(title, 16., ink(p)).line_height(px(24.)))
            .child(
                row()
                    .gap(px(8.))
                    .when(!profile.is_empty(), |r| r.child(badge(profile, brand(p))))
                    .child(tiny(
                        format!(
                            "{}    {} 字",
                            string(&doc["year"]),
                            count(raw.chars().count())
                        ),
                        p,
                    )),
            );
        for key in ["author", "institution", "source", "keyword_field"] {
            if let Some(s) = doc[key].as_str().filter(|v| !v.is_empty()) {
                body = body.child(
                    col()
                        .gap(px(3.))
                        .child(tiny(results::column_name(key), p))
                        .child(text(clip(s, 188), 13., ink(p)).line_height(px(20.))),
                );
            }
        }
        body = body
            .child(hairline(p))
            .child(bold("原始正文", 13., muted(p)))
            .child(text(clip(raw, 12500), 14., ink(p)).line_height(px(24.)));
        if raw.chars().count() > 12500 {
            body = body.child(link("full-document", "编辑器中查看全文", p).on_click(
                cx.listener(|s, _, w, cx| s.edit_document(s.grid.items.selected, w, cx)),
            ));
        }
        paper(p)
            .bg(rgb(wash(p)))
            .w(relative(if self.panel_width < 800. { 0.44 } else { 0.365 }))
            .h_full()
            .child(scroll("doc-preview", &self.inspector, body))
    }

    pub(crate) fn skipped(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(v) = self.last_import.as_ref() {
            let mut fields = ingest::conflicts(v)
                .map(|issue| {
                    Item::note(
                        if issue["new_doc_id"].is_string() {
                            "另存编号"
                        } else {
                            "已跳过"
                        },
                        ingest::issue_text(issue),
                    )
                })
                .collect::<Vec<_>>();
            for source in rows(&v["source_files"]) {
                if let Some(path) = source["decision_log"].as_str() {
                    fields.push(Item::note(
                        &format!("完整记录 · {}", field(source, "name")),
                        path,
                    ));
                }
            }
            self.show(
                Self::import_receipt(
                    Form::new("导入记录", fields).detail("跳过与改号各显示前 10 条。打开记录文件夹，在文本编辑器中按下面的文件名查看逐行明细。"),
                    rows(&v["source_files"]),
                ),
                w,
                cx,
            );
        }
    }
}
// The empty corpus is the landing page immediately after Ctrl+N. Keep the
// file and manual paths side-by-side, and make the entire pane a drop target.
impl Studio {
    fn first_import(&self, p: Palette, cx: &Context<Self>) -> Div {
        let tight = self.height < 590.;
        let page = |left: f32, top: f32, color: u32| {
            col()
                .absolute()
                .top(px(top))
                .left(px(left))
                .w(px(50.))
                .h(px(59.))
                .bg(rgb(area(p)))
                .rounded(px(9.))
                .border_1()
                .border_color(tint(color, 72))
                .gap(px(4.))
                .p(px(8.))
                .shadow(p.floating_shadow(false))
                .children([17., 31., 27., 31.].map(|width| {
                    div()
                        .h(px(3.))
                        .w(px(width))
                        .rounded_full()
                        .bg(tint(color, if width == 17. { 225 } else { 96 }))
                }))
        };
        let illustration = div()
            .relative()
            .w(px(138.))
            .h(px(91.))
            .flex_shrink_0()
            .child(
                div()
                    .absolute()
                    .left(px(16.))
                    .top(px(16.))
                    .w(px(106.))
                    .h(px(66.))
                    .rounded(px(13.))
                    .bg(gradient(0x1abdba, 0x1d65ed, 125.)),
            )
            .child(page(27., 10., teal(p)))
            .child(page(61., 0., brand(p)))
            .child(
                row()
                    .absolute()
                    .left(px(12.))
                    .bottom(px(4.))
                    .w(px(114.))
                    .h(px(47.))
                    .rounded(px(13.))
                    .border_1()
                    .border_color(tint(0xffffff, 140))
                    .bg(p.material(
                        Glass::Frosted,
                        rgb(if p.dark { 0x23416b } else { 0xdcefff }),
                    ))
                    .justify_center()
                    .overflow_hidden()
                    .child(
                        row()
                            .size_full()
                            .justify_center()
                            .rounded(px(13.))
                            .bg(tint(0x1066df, 126))
                            .child(icon(Icon::FileUp, 24., 0xffffff)),
                    ),
            );
        col()
            .flex_1()
            .min_h_0()
            .justify_center()
            .items_center()
            .gap(px(if tight { 8. } else { 13. }))
            .child(illustration)
            .child(
                self.orb_mark(
                    bold("拖放文件到这里", 22., ink(p))
                        .line_height(px(32.))
                        .relative(),
                    coach::Subject::Reading,
                ),
            )
            .child(
                self.orb_mark(
                    text(
                        "支持 TXT、CSV、TSV、Excel、JSON 和 JSONL，可同时导入多份文件。",
                        14.,
                        muted(p),
                    )
                    .max_w(px(500.))
                    .text_center()
                    .line_height(px(22.))
                    .relative(),
                    coach::Subject::Reading,
                ),
            )
            .child(
                row()
                    .flex_shrink_0()
                    .mt(px(6.))
                    .gap(px(12.))
                    .child(
                        button("import", Icon::FolderOpen, "选择文件", true, cx)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| s.pick_corpus(w, cx))),
                    )
                    .child(
                        button("new-document", Icon::Plus, "新建文档", false, cx)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| s.edit_document(None, w, cx))),
                    ),
            )
            .child(tiny(
                "Ctrl+I 选择文件   ·   Ctrl+V 粘贴文件   ·   确认前可预览正文",
                p,
            ))
    }
}
