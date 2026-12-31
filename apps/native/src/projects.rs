use super::*;
use overview::tutorial;
use shell::Confirm;

mod guide;

impl Studio {
    // The card may name a project other than the active project.
    pub(crate) fn request_delete_project(
        &mut self,
        id: &str,
        name: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask(
            Question::new(
                "删除本地项目？",
                format!("永久删除「{name}」及其中的语料、流程、运行记录与导出文件。"),
                "删除项目",
            )
            .destructive(),
            Confirm::Submit(Op::DeleteProject, json!({"project_id":id})),
            w,
            cx,
        );
    }

    pub fn pick_package(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.choose_files(
            files::Kind::Project,
            |s, files, w, cx| {
                if !files[0]
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("tfproj"))
                {
                    s.notice.error("请选择 .tfproj 项目包");
                    return;
                }
                s.send(Op::ImportProjectPackage, json!({"path":files[0]}), w, cx)
            },
            w,
            cx,
        )
    }
    pub fn new_project(&mut self, template: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.show(Self::new_project_form(template, "", ""), w, cx)
    }

    pub(crate) fn new_project_form(template: &str, name: &str, description: &str) -> Form {
        let id = template.to_string();
        let mut fields = vec![
            Item::line("name", "项目名称", name).required(),
            Item::line("description", "研究目标与备注", description).multi(82.),
        ];
        let detail = if id.is_empty() {
            fields.push(
                Item::flag("starter", "加入基础工作流和内置词表", false)
                    .hint("不勾选时使用空白画布。"),
            );
            "新项目的语料库和运行记录为空。"
        } else {
            "从模板复制导入配置、词表和工作流。文档与运行记录保持为空。"
        };
        Form::new(
            if id.is_empty() {
                "新建项目"
            } else {
                "从模板创建"
            },
            fields,
        )
        .detail(detail)
        .with_role(if id.is_empty() {
            forms::FormRole::NewProject
        } else {
            forms::FormRole::ProjectFromTemplate
        })
        .commit("创建项目", move |s, mut data, w, cx| {
            data["name"] = json!(field(&data, "name").trim());
            if id.is_empty() {
                let starter = data["starter"] == true;
                if let Some(fields) = data.as_object_mut() {
                    fields.remove("starter");
                }
                data["empty"] = json!(!starter);
                s.send(Op::CreateProject, data, w, cx)
            } else {
                data["template_id"] = json!(id);
                s.send(Op::CreateProjectFromTemplate, data, w, cx)
            }
            Ok(())
        })
    }
    pub fn edit_project(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(pr) = self.project() else { return };
        self.show(
            Form::new(
                "项目设置",
                vec![
                    Item::line("name", "项目名称", pr.name.clone()).required(),
                    Item::line("description", "研究目标与备注", pr.description.clone()).multi(164.),
                ],
            )
            .with_role(forms::FormRole::ProjectSettings)
            .commit("保存", |s, mut data, w, cx| {
                data["id"] = json!(s.pid());
                s.send(Op::SaveProject, data, w, cx);
                Ok(())
            }),
            w,
            cx,
        )
    }
    pub fn project_info(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(pr) = self.project() {
            let path = self
                .ws
                .active_summary()
                .map(|s| s.path.display().to_string())
                .unwrap_or_default();
            self.show(
                Form::new(
                    "项目详情",
                    vec![
                        Item::note("名称", pr.name.clone()),
                        Item::note("研究目标与备注", pr.description.clone()),
                        Item::note("工作流", self.ws.workflow().map_or("", |g| &g.name)),
                        Item::note(
                            "文档 / 运行",
                            format!(
                                "{} 篇文档 · {} 次运行",
                                self.ws.corpus.len(),
                                pr.run_history.len()
                            ),
                        ),
                        Item::note("保存位置", path),
                        Item::note("项目编号", pr.id.clone()),
                    ],
                ),
                w,
                cx,
            )
        }
    }
    pub fn template_form(&mut self, v: Value, w: &mut Window, cx: &mut Context<Self>) {
        let list = rows(&v);
        if list.is_empty() {
            self.notice
                .attention("还没有项目模板，可从项目列表保存一份");
            return;
        }
        self.show(
            Form::new(
                "使用项目模板",
                vec![Item::pick(
                    "template",
                    "选择模板",
                    field(&list[0], "id"),
                    list.iter()
                        .map(|r| (string(&r["id"]), clip(field(r, "name"), 27)))
                        .collect(),
                )],
            )
            .with_role(forms::FormRole::ChooseTemplate)
            .commit("下一步", |s, v, w, cx| {
                s.new_project(field(&v, "template"), w, cx);
                Ok(())
            }),
            w,
            cx,
        )
    }
    pub(crate) fn duplicate_project(
        &mut self,
        id: String,
        name: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show(
            Form::new(
                "复制项目",
                vec![Item::line("name", "副本名称", format!("{name} 副本")).required()],
            )
            .with_role(forms::FormRole::DuplicateProject)
            .commit("创建副本", move |s, mut v, w, cx| {
                v["project_id"] = json!(id);
                s.send(Op::DuplicateProject, v, w, cx);
                Ok(())
            }),
            w,
            cx,
        )
    }
    pub(crate) fn save_template(
        &mut self,
        id: String,
        name: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show(
            Form::new(
                "保存为项目模板",
                vec![
                    Item::line("name", "模板名称", name).required(),
                    Item::line("description", "说明", "").multi(80.),
                ],
            )
            .detail("复用导入配置、词表和工作流，保留原项目的语料与结果。")
            .with_role(forms::FormRole::SaveTemplate)
            .commit("保存模板", move |s, mut v, w, cx| {
                v["project_id"] = json!(id);
                s.send(Op::SaveProjectTemplate, v, w, cx);
                Ok(())
            }),
            w,
            cx,
        );
    }
    pub fn projects(&self, p: Palette, cx: &Context<Self>) -> Div {
        let q = self.query.trim().to_lowercase();
        let summaries = &self.ws.recent_projects;
        let target = self.coach_target();
        let guided_open = target.and_then(|id| guide::open_index(summaries, self.pid(), &q, id));
        let mut body = col().p(px(22.)).gap(px(12.)).child(
            row()
                .gap(px(10.))
                .child(
                    self.coach_frame(
                        "project-search",
                        self.orb_region(
                            div()
                                .relative()
                                .flex_1()
                                .max_w(px(350.))
                                .child(search_field(p, &self.search)),
                            "projects-toolbar",
                        ),
                        p,
                    ),
                )
                .child(gap())
                .child(
                    link("migrate-project", "迁移旧项目", p)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.pick_migration(w, cx))),
                )
                .child(
                    button("choose-template", Icon::BookCopy, "从模板创建", false, cx)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| {
                            s.send(Op::ListProjectTemplates, json!({}), w, cx)
                        })),
                ),
        );
        if !self.ws.index_warnings.is_empty() {
            let n = self.ws.index_warnings.len();
            body = body.child(
                row()
                    .gap(px(8.))
                    .child(icon(Icon::TriangleAlert, 16., p.amber))
                    .child(text(format!("有 {n} 条项目读取提示"), 13., ink(p)))
                    .child(
                        link("index-details", "查看原因", p)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.details("工作区读取提示", &json!(s.ws.index_warnings), w, cx);
                            })),
                    ),
            );
        }
        let mut total = 0;
        for (i, pr) in summaries
            .iter()
            .enumerate()
            .filter(|(_, pr)| guide::matches(pr, &q))
        {
            total += 1;
            let active = self.pid() == pr.id;
            let id = pr.id.clone();
            let copy = pr.id.clone();
            let name = pr.name.clone();
            let folder = pr.path.clone();
            let save_id = pr.id.clone();
            let backup = pr.id.clone();
            let del_id = pr.id.clone();
            let del_name = pr.name.clone();
            let template = pr.name.clone();
            let time = timestamp(&pr.updated_at);
            let description = overview::project_notes(&pr.description)
                .map_or_else(|| pr.path.to_string_lossy().into_owned(), str::to_owned);
            let open = link(("open-project", i), "进入", p)
                .child(icon(Icon::ArrowRight, 14., brand(p)))
                .on_click(cx.listener(move |s, _, w, cx| {
                    if active {
                        s.go(Page::Overview, w, cx)
                    } else {
                        s.send(Op::OpenProject, json!({"project_id":id}), w, cx)
                    }
                }));
            // The assistant's reference-project shortcut points to the same
            // ordinary Enter action. No extra control or layout is required.
            let open = tutorial::probe_alias(
                format!("open-project-{}", pr.id),
                tutorial::summary(pr).map(|l| format!("tutorial-open-{}", l.number)),
                open,
            );
            let open = if let Some(id) = target.filter(|_| guided_open == Some(i)) {
                self.coach_frame(id, open, p)
            } else {
                self.orb_exclusion(open)
            };
            let action = |button| self.guide_project_action(button, target.filter(|_| active), p);
            let heading_row = row()
                .gap(px(9.))
                .child(heading(pr.name.clone(), p).min_w_0())
                .when(active, |d| d.child(badge("当前", brand(p))));
            let summary = row()
                .gap(px(13.))
                .child(tag_icon(
                    Icon::Folder,
                    if active { brand(p) } else { teal(p) },
                    42.,
                ))
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .child(heading_row)
                        .child(tiny(description, p).truncate()),
                )
                .child(open);
            let metadata = format!(
                "{} 篇文档   ·   {} 次运行   ·   {}",
                count(pr.document_count),
                pr.run_count,
                time
            );
            let tools = row()
                .gap(px(6.))
                .pl(px(2.))
                .child(tiny(metadata, p))
                .child(gap())
                .child(action(
                    mini(("open-path", i), Icon::FolderOpen, "打开项目目录", p)
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&folder))),
                ))
                .child(action(
                    mini(("copy-project", i), Icon::Copy, "复制项目", p).on_click(cx.listener(
                        move |s, _, w, cx| s.duplicate_project(copy.clone(), &name, w, cx),
                    )),
                ))
                .child(action(
                    mini(("project-template", i), Icon::BookCopy, "保存为模板", p).on_click(
                        cx.listener(move |s, _, w, cx| {
                            s.save_template(save_id.clone(), template.clone(), w, cx)
                        }),
                    ),
                ))
                .child(action(
                    mini(("backup", i), Icon::FileArchive, "导出项目包", p).on_click(cx.listener(
                        move |s, _, w, cx| {
                            s.save_as(
                                &format!("{backup}.tfproj"),
                                Op::ExportProjectBackup,
                                json!({"project_id":backup}),
                                w,
                                cx,
                            )
                        },
                    )),
                ))
                .child(action(
                    mini(("remove", i), Icon::Trash, "删除项目", p).on_click(cx.listener(
                        move |s, _, w, cx| s.request_delete_project(&del_id, &del_name, w, cx),
                    )),
                ));
            let card = paper(p)
                .when(active, |d| {
                    d.bg(rgb(area(p)).blend(tint(brand(p), 7)))
                        .border_color(rgb(area(p)).blend(tint(brand(p), 115)))
                })
                .p(px(17.))
                .gap(px(9.))
                .flex_shrink_0()
                .child(summary)
                .child(tools)
                .when(total == 1, |card| {
                    self.orb_region(card.relative(), "projects-list")
                });
            body = body.child(card);
        }
        if total == 0 {
            body = body.child(blank(
                Icon::FolderPlus,
                if summaries.is_empty() {
                    "创建你的第一个项目"
                } else {
                    "没有匹配的项目"
                },
                if summaries.is_empty() {
                    "新建一个本地项目，或打开已备份的 .tfproj 包。"
                } else {
                    "更换关键词后重试。"
                },
                p,
            ));
        }
        scroll("projects", &self.scroll, body)
    }
}
