use super::*;
use crate::forms::FieldRole;
mod preview;
mod targets;

pub struct DictionaryState {
    pub kind: String,
    pub audit_route: usize,
    pub table: String,
    pub loaded: std::sync::Arc<Value>,
}
impl Default for DictionaryState {
    fn default() -> Self {
        Self {
            kind: "stopwords".into(),
            audit_route: 1,
            table: String::new(),
            loaded: Default::default(),
        }
    }
}
impl DictionaryState {
    fn writable<'a>(&self, tables: &'a [model::Sheet]) -> Option<&'a model::Sheet> {
        tables
            .iter()
            .find(|t| t.editable && !t.built_in && t.id == self.table)
            .or_else(|| tables.iter().find(|t| t.editable && !t.built_in))
    }

    pub fn sync(&mut self, ws: &Workspace) {
        if self.audit_route > 1
            && ws
                .current_project
                .as_ref()
                .and_then(Project::latest)
                .is_none_or(|r| rows(&r["execution_plan"]["text_routes"]).len() < self.audit_route)
        {
            self.audit_route = 1;
        }
        let Some(coll) = ws
            .current_project
            .as_ref()
            .and_then(|p| p.dictionary_set.collections.get(&self.kind))
        else {
            return;
        };
        if !coll.tables.iter().any(|t| t.id == self.table) {
            self.table = coll
                .tables
                .first()
                .map(|t| t.id.clone())
                .unwrap_or_default();
            self.loaded = Default::default();
        }
    }
}
impl Studio {
    pub fn load_sheet(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.dict.table.is_empty() {
            // A blank project has categories, but no table request whose
            // completion would otherwise redraw the newly selected category.
            cx.notify();
            return;
        }
        let key = textflow_core::result_key("audit_table", self.dict.audit_route);
        let audit = self
            .project()
            .is_some_and(|p| p.result_counts.get(&key).copied().unwrap_or(0) > 0)
            && self.dict.kind != "custom_lexicon";
        self.send(
            Op::LoadTable,
            json!({"kind":self.dict.kind,"table_id":self.dict.table,"with_audit":audit,"audit_route":self.dict.audit_route,
                "with_phrase_preview":self.dict.kind=="phrase_lexicon" || needs_target(&self.dict.kind)}),
            w,
            cx,
        )
    }
}
use anyhow::ensure;
use shell::Confirm;

pub fn dictionary_label(kind: &str) -> &str {
    match kind {
        "custom_lexicon" => "自定义词典",
        "phrase_lexicon" => "短语保护",
        "stopwords" => "停用词",
        "synonym_map" => "同义词",
        "near_synonym_map" => "近义词",
        "exclusion_terms" => "排除词",
        "standard_terms" => "标准词",
        "regex_rules" | "regex_rule" => "正则规则",
        "pos_filter" => "中文词性过滤",
        "english_lemma" => "英文词形还原",
        "review_negation" => "短评否定搭配",
        "number_normalization" => "数字归一",
        "time_normalization" => "时间归一",
        "traditional_to_simplified" => "繁简转换",
        _ => kind,
    }
}
pub fn needs_target(kind: &str) -> bool {
    matches!(kind, "synonym_map" | "near_synonym_map" | "standard_terms")
}

fn parse_entries(raw: &str, kind: &str) -> anyhow::Result<Vec<Value>> {
    let mut entries = vec![];
    for (i, line) in raw.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let (left, right) = line
            .split_once('\t')
            .or_else(|| line.split_once("=>"))
            .unwrap_or((line, ""));
        let source = left.trim();
        let target = right.trim();
        ensure!(!source.is_empty(), "第 {} 行缺少原词", i + 1);
        ensure!(
            !needs_target(kind) || !target.is_empty(),
            "第 {} 行缺少目标词",
            i + 1
        );
        entries.push(json!({"source":source,"target":target,"enabled":true}));
    }
    ensure!(!entries.is_empty(), "请输入有效词条。");
    Ok(entries)
}

impl Studio {
    pub(super) fn switch_dictionary(
        &mut self,
        kind: String,
        table: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() {
            return;
        }
        self.dict.kind = kind;
        self.dict.table = table;
        self.dict.loaded = Default::default();
        self.dict.sync(&self.ws);
        self.grid.reset();
        self.clear_query(w, cx);
        if self.page == Page::Dictionary {
            self.load_sheet(w, cx)
        } else {
            self.go(Page::Dictionary, w, cx)
        }
    }
    pub(crate) fn entry_details(&mut self, record: &Value, w: &mut Window, cx: &mut Context<Self>) {
        self.show(
            Self::details_form("词条详情", record).with_role(forms::FormRole::EntryDetails),
            w,
            cx,
        )
    }

    pub fn new_sheet(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let kinds = model::DICTIONARIES
            .iter()
            .map(|k| (k.to_string(), dictionary_label(k).to_string()))
            .collect();
        self.show(
            Form::new(
                "新建词表",
                vec![
                    Item::pick("kind", "词表类型", self.dict.kind.clone(), kinds).expandable(),
                    Item::line("name", "词表名称", "").required(),
                ],
            )
            .with_role(forms::FormRole::NewSheet)
            .commit("创建", |s, mut data, w, cx| {
                s.dict.kind = string(&data["kind"]);
                data["operation"] = json!("create");
                s.send(Op::EditTable, data, w, cx);
                Ok(())
            }),
            w,
            cx,
        )
    }
    pub(crate) fn edit_target(&self) -> Option<&model::Sheet> {
        let tables = &self
            .project()?
            .dictionary_set
            .collections
            .get(&self.dict.kind)?
            .tables;
        self.dict.writable(tables)
    }
    pub fn edit_entry(&mut self, index: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.edit_target() else {
            self.new_sheet(w, cx);
            return;
        };
        let target = sheet.id.clone();
        let descr = format!(
            "写入「{} / {}」{}",
            dictionary_label(&self.dict.kind),
            sheet.name,
            if sheet.enabled {
                ""
            } else {
                " · 该表当前已停用"
            }
        );
        let item = index.and_then(|i| rows(&self.dict.loaded["entries"]).get(i));
        let edit = item.is_some();
        let item = item.cloned().unwrap_or_default();
        let kind = self.dict.kind.clone();
        let entry_kind = if kind == "regex_rules" {
            FieldRole::Regex
        } else {
            FieldRole::General
        };
        let mut fields = vec![
            Item::line(
                "source",
                if kind == "regex_rules" {
                    "正则表达式"
                } else {
                    "词条或短语"
                },
                string(&item["source"]),
            )
            .with_field(entry_kind)
            .required(),
        ];
        if needs_target(&kind)
            || matches!(kind.as_str(), "regex_rules" | "phrase_lexicon")
            || !item["target"].is_null()
        {
            let goal = Item::line(
                "target",
                if kind == "regex_rules" {
                    "替换为（留空删除）"
                } else if kind == "phrase_lexicon" {
                    "统计用词（可留空，自动保留整条短语）"
                } else {
                    "目标词"
                },
                string(&item["target"]),
            )
            .with_field(entry_kind);
            fields.push(if needs_target(&kind) {
                goal.required()
            } else {
                goal
            });
        }
        fields.push(Item::line("notes", "备注", string(&item["notes"])).multi(72.));
        fields.push(Item::flag("enabled", "启用词条", item["enabled"] != false));
        self.show(
            self.entry_preview(
                Form::new(if edit { "编辑词条" } else { "添加词条" }, fields).with_role(if edit {
                    forms::FormRole::EditEntry
                } else {
                    forms::FormRole::AddEntry
                }),
                false,
            )
            .detail(descr)
            .commit("保存词条", move |s, v, w, cx| {
                s.send(
                    Op::EditTable,
                    json!({"kind":kind,"table_id":target,"entry_id":item["id"],
                    "operation":if edit{"update"}else{"append"},"entries":[v]}),
                    w,
                    cx,
                );
                Ok(())
            }),
            w,
            cx,
        )
    }
    pub(crate) fn batch_terms(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.edit_target() else {
            self.new_sheet(w, cx);
            return;
        };
        let id = sheet.id.clone();
        let kind = self.dict.kind.clone();
        self.show(
            self.entry_preview(
                Form::new(
                    "批量添加词条",
                    vec![
                        Item::line("rows", "每行一个词条", "")
                            .multi(215.)
                            .required()
                            .hint(
                                "可从表格复制两列，或用 => 分隔原词和目标词。短语内部可保留空格。",
                            ),
                    ],
                ),
                true,
            )
            .detail(format!("{}  /  {}", dictionary_label(&kind), sheet.name))
            .commit("批量添加", move |s, v, w, cx| {
                let entries = parse_entries(field(&v, "rows"), &kind)?;
                s.send(
                    Op::EditTable,
                    json!({"kind":kind,"table_id":id,"operation":"append","entries":entries}),
                    w,
                    cx,
                );
                Ok(())
            }),
            w,
            cx,
        )
    }
    pub(crate) fn import_dictionary(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.choose_files(
            files::Kind::Dictionary,
            |s, files, w, cx| {
                s.send(
                    Op::ImportDictionarySheet,
                    json!({"kind":s.dict.kind,"path":files[0]}),
                    w,
                    cx,
                )
            },
            w,
            cx,
        )
    }
    pub(crate) fn remove_entry(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.selected().as_deref() {
            self.ask(Question::new("删除项目词条？",format!("删除「{}」，下一次运行不再应用这一条记录。",clip(field(entry,"source"),60)),"删除").destructive(),
                Confirm::Submit(Op::EditTable,json!({"kind":self.dict.kind,"table_id":self.dict.table,"operation":"remove","entry_id":entry["id"]})),w,cx)
        }
    }

    fn dictionary_category(&self, p: Palette, cx: &Context<Self>) -> Div {
        let picker = Picker::new(
            "category",
            "类型",
            model::DICTIONARIES
                .iter()
                .map(|k| Choice::new(dictionary_label(k), self.dict.kind == *k, k.to_string()))
                .collect(),
            cx.listener(|s, k: &String, w, cx| {
                s.switch_dictionary(k.clone(), String::new(), w, cx)
            }),
        );
        // In a narrow window all eight categories share this one trigger.
        // Keep sheet, entry and toolbar actions off the category picker.
        let control = self.orb_region(
            row().relative().flex_shrink_0().child(picker),
            "dictionary-category",
        );
        match self.coach_target() {
            Some(kind) if model::DICTIONARIES.contains(&kind) => self.coach_frame(kind, control, p),
            _ => control,
        }
    }

    pub(crate) fn dictionary_columns(&self) -> grid::Columns {
        let mut cols = grid::columns(&[
            ("source", "词条", 30.),
            ("target", "目标词", 22.),
            ("enabled", "状态", 14.),
            ("notes", "备注", 18.),
        ]);
        if self.dict.kind != "custom_lexicon" {
            cols.insert(3, ("last_hits".into(), "上次命中".into(), 16.));
        }
        cols
    }

    pub fn dictionaries(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(pr) = self.project() else {
            return col();
        };
        let wide = self.panel_width >= 880.;
        let kinds = &pr.dictionary_set.collections;
        let layout = self.dictionary_layout(p, cx, wide, pr);
        // A migrated dictionary may omit the previously selected category.
        // Keep the same compact picker available even before a sheet exists.
        let empty_body = || {
            col().flex_1().when(!wide && !kinds.is_empty(), |d| {
                d.child(row().child(self.dictionary_category(p, cx)))
            })
        };
        let Some(collection) = kinds.get(&self.dict.kind) else {
            return layout.child(empty_body().child(blank(
                Icon::BookOpen,
                "未配置词表",
                "请选择其他词表分类。",
                p,
            )));
        };
        let Some(sheet) = collection.tables.iter().find(|t| self.dict.table == t.id) else {
            let kind = dictionary_label(&self.dict.kind);
            let hint = match self.dict.kind.as_str() {
                "phrase_lexicon" => {
                    "分词时保留整条短语。新流程按词界匹配，AI 不会拆开 train。旧流程可在切词节点切换模式。"
                }
                "stopwords" => {
                    "把无需统计的词写入停用词表。要让分词保留完整词组，请选「短语保护」。"
                }
                _ => "新建项目词表后即可添加词条，也可以直接导入同类型的 JSON 词表。",
            };
            return layout.child(
                empty_body().child(
                    blank(
                        Icon::BookOpenText,
                        &format!("「{kind}」还没有词表"),
                        hint,
                        p,
                    )
                    .child(
                        row()
                            .gap(px(9.))
                            .child(
                                button("empty-create-sheet", Icon::Plus, "新建词表", true, cx)
                                    .on_click(cx.listener(|s, _, w, cx| s.new_sheet(w, cx))),
                            )
                            .child(
                                button(
                                    "empty-import-sheet",
                                    Icon::FileUp,
                                    "导入 JSON 词表",
                                    false,
                                    cx,
                                )
                                .guided(self, p)
                                .on_click(cx.listener(|s, _, w, cx| s.import_dictionary(w, cx))),
                            )
                            .map(|d| self.orb_region(d.relative(), "dictionary-empty")),
                    ),
                ),
            );
        };
        let choices = collection
            .tables
            .iter()
            .map(|t| {
                Choice::new(
                    clip(&t.name, if wide { 23 } else { 16 }),
                    t.id == sheet.id,
                    t.id.clone(),
                )
                .hint(if !t.enabled {
                    "停用"
                } else if t.built_in {
                    "内置"
                } else {
                    "项目"
                })
            })
            .collect();
        let selector = Picker::new(
            "dict-sheet",
            "词表",
            choices,
            cx.listener(|s, key: &String, w, cx| {
                s.switch_dictionary(s.dict.kind.clone(), key.clone(), w, cx)
            }),
        );
        let toggle = Switch::new(
            "dict-enable",
            "启用",
            sheet.enabled,
            cx.listener(|s, _, w, cx| {
                if s.busy.is_none() && s.dict.current_loaded() {
                    s.send(
                        Op::EditTable,
                        json!({"kind":s.dict.kind,"table_id":s.dict.table,"operation":"enable","enabled":s.dict.loaded["enabled"] != true}),
                        w,
                        cx,
                    );
                }
            }),
        );
        let top = row()
            .gap(px(8.))
            .flex_shrink_0()
            .when(!wide, |d| d.child(self.dictionary_category(p, cx)))
            .child(self.coach_frame("dict-sheet", row().child(selector), p))
            .child(gap())
            .child(self.coach_frame(
                "dict-enable",
                row().relative().flex_shrink_0().child(toggle),
                p,
            ));
        let actions = row()
            .gap(px(6.))
            .flex_shrink_0()
            .child(self.search_row(p))
            .when(!self.query.is_empty(), |d| {
                d.child(overview::tutorial::probe(
                    "dict-clear-query",
                    link("dict-clear-query", "显示全部", p)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| {
                            s.clear_query(w, cx);
                            cx.notify();
                        })),
                ))
            })
            .child(
                link("batch-entry", "批量添加", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.batch_terms(w, cx))),
            )
            .child(
                mini("import-sheet", Icon::FileUp, "导入 JSON 词表", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.import_dictionary(w, cx))),
            )
            .child(
                mini("export-sheet", Icon::FileDown, "导出当前词表", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.save_as(
                            &format!("{}.json", s.dict.kind),
                            Op::ExportDictionarySheet,
                            json!({"kind":s.dict.kind,"table_id":s.dict.table}),
                            w,
                            cx,
                        )
                    })),
            );
        let mut content = col()
            .flex_1()
            .h_full()
            .gap(px(13.))
            .child(self.orb_region(top.relative(), "dictionary-sheet"))
            .child(
                row()
                    .gap(px(8.))
                    .child(badge(
                        if sheet.built_in {
                            "内置只读"
                        } else {
                            "项目词表"
                        },
                        if sheet.built_in { p.amber } else { teal(p) },
                    ))
                    .child(tiny(collection.description.clone(), p))
                    .child(gap())
                    .child(
                        mini("dict-desc", Icon::Info, "查看词表说明与来源", p)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| {
                                let d = &s.dict.loaded;
                                s.show(
                                    Form::new(
                                        "词表信息",
                                        vec![
                                            Item::note("名称", string(&d["name"])),
                                            Item::note("说明", string(&d["description"])),
                                            Item::note("版本", string(&d["version"])),
                                            Item::note("来源", string(&d["source_url"])),
                                            Item::note("编号", string(&d["id"])),
                                        ],
                                    ),
                                    w,
                                    cx,
                                )
                            })),
                    ),
            )
            .child(self.orb_region(actions.relative(), "dictionary-tools"));
        if let Some(run) = pr.latest()
            && let names = rows(&run["execution_plan"]["route_names"])
            && names.len() > 1
            && self.dict.kind != "custom_lexicon"
        {
            let choices = names
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    Choice::new(
                        format!("{} · {}", i + 1, clip(v.as_str().unwrap_or_default(), 16)),
                        self.dict.audit_route == i + 1,
                        (i + 1).to_string(),
                    )
                })
                .collect();
            content = content.child(
                row()
                    .flex_shrink_0()
                    .gap(px(12.))
                    .child(
                        self.coach_frame(
                            "audit-route",
                            row().child(
                                Picker::new(
                                    "audit-route",
                                    "命中来源",
                                    choices,
                                    cx.listener(|s, v: &String, w, cx| {
                                        if let Ok(route) = v.parse::<usize>()
                                            && route != s.dict.audit_route
                                            && s.busy.is_none()
                                        {
                                            s.dict.audit_route = route;
                                            s.dict.loaded = Default::default();
                                            s.load_sheet(w, cx);
                                        }
                                    }),
                                )
                                .probe("audit-route"),
                            ),
                            p,
                        ),
                    )
                    .child(tiny("按上一次运行的路径查看规则命中", p)),
            );
        }
        if self.dict.loaded.is_null() {
            content = content.child(blank(Icon::BookOpen, "读取词表中", "正在载入所选词条。", p));
        } else if rows(&self.dict.loaded["entries"]).is_empty() {
            let populated = collection
                .tables
                .iter()
                .filter(|t| t.id != sheet.id && t.entry_count > 0);
            if let Some(other) = populated.clone().max_by_key(|t| t.entry_count) {
                let total = count(populated.map(|t| t.entry_count).sum());
                let target = other.id.clone();
                let label = format!(
                    "查看{}  ·  {} 条",
                    clip(&other.name, 15),
                    count(other.entry_count)
                );
                content = content.child(
                    blank(
                        Icon::BookOpenText,
                        "当前词表为空",
                        format!("此分类的 {total} 个词条在其他词表中。可在这里添加项目专用词条。"),
                        p,
                    )
                    .py(px(4.))
                    .gap(px(6.))
                    .child(
                        row()
                            .on_children_prepainted(|_bounds, _, _cx| {
                                #[cfg(feature = "capture")]
                                gpui_liquid_glass::capture::record("dict-populated", &_bounds, _cx)
                            })
                            .child(link("dict-populated", label, p).guided(self, p).on_click(
                                cx.listener(move |s, _, w, cx| {
                                    s.switch_dictionary(s.dict.kind.clone(), target.clone(), w, cx)
                                }),
                            )),
                    ),
                );
            } else {
                content = content.child(blank(
                    Icon::BookOpenText,
                    "这张词表还是空的",
                    "可手动录入、批量粘贴或导入已有词表。",
                    p,
                ));
            }
        } else {
            let cols = self.dictionary_columns();
            content = content.child(self.grid_view(cols, p, cx));
        }
        content = content.child(
            row()
                .gap(px(8.))
                .flex_shrink_0()
                .child(tiny(
                    if sheet.built_in {
                        "可切换内置词表，新增内容写入项目词表"
                    } else {
                        "双击词条编辑，重新运行后应用"
                    },
                    p,
                ))
                .child(gap())
                .when(self.selected().as_deref().is_some(), |d| {
                    d.child(
                        mini("entry-details", Icon::Eye, "词条详情", p)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| {
                                if let Some(v) = s.selected().as_deref().cloned() {
                                    s.entry_details(&v, w, cx)
                                }
                            })),
                    )
                    .when(sheet.editable && !sheet.built_in, |d| {
                        d.child(overview::tutorial::probe(
                            "edit-entry",
                            mini("edit-entry", Icon::Pencil, "编辑词条", p)
                                .guided(self, p)
                                .on_click(cx.listener(|s, _, w, cx| {
                                    s.edit_entry(s.grid.items.selected, w, cx)
                                })),
                        ))
                        .child(
                            mini("delete-entry", Icon::Trash, "删除词条", p)
                                .guided(self, p)
                                .on_click(cx.listener(|s, _, w, cx| s.remove_entry(w, cx))),
                        )
                    })
                }),
        );
        layout.child(content)
    }

    fn dictionary_layout(&self, p: Palette, cx: &Context<Self>, wide: bool, pr: &Project) -> Div {
        let kinds = &pr.dictionary_set.collections;
        let mut layout = row()
            .flex_1()
            .items_stretch()
            .min_h_0()
            .p(px(17.))
            .gap(px(19.));
        if wide {
            let entries = model::DICTIONARIES.iter().filter_map(|k| {
                let coll = kinds.get(*k)?;
                let len = coll.tables.iter().map(|s| s.entry_count).sum();
                let active = self.dict.kind == *k;
                let name = k.to_string();
                Some(
                    tap(name.clone())
                        .w_full()
                        .h(px(47.))
                        .px(px(10.))
                        .rounded(px(10.))
                        .justify_between()
                        .when(active, |d| d.bg(tint(brand(p), 25)))
                        .when(!active, |d| d.hover(move |s| s.bg(rgb(wash(p)))))
                        .guided(self, p)
                        .child(text(
                            dictionary_label(k),
                            13.,
                            if active { brand(p) } else { ink(p) },
                        ))
                        .child(tiny(count(len), p))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.switch_dictionary(name.clone(), String::new(), w, cx)
                        })),
                )
            });
            layout = layout
                .child(
                    col()
                        .w(px(176.))
                        .gap(px(10.))
                        .child(heading("词表分类", p))
                        .child(scroll(
                            "dictionary-kinds",
                            &self.aux,
                            col().gap(px(4.)).children(entries),
                        ))
                        .map(|d| self.orb_region(d.relative(), "dictionary-category")),
                )
                .child(div().w(px(1.)).bg(rgb(line(p))));
        }
        layout
    }
}

#[cfg(test)]
mod tests {
    use super::{DictionaryState, model, parse_entries};

    #[test]
    fn first_entry_writes_to_the_new_empty_sheet_even_with_an_older_sibling() {
        let mut state = DictionaryState::default();
        assert!(state.writable(&[]).is_none());
        let sheet = |id: &str| model::Sheet {
            id: id.into(),
            name: "项目短语".into(),
            description: String::new(),
            editable: true,
            built_in: false,
            enabled: true,
            entry_count: 0,
        };
        state.kind = "phrase_lexicon".into();
        state.table = "new".into();
        assert_eq!(state.writable(&[sheet("new")]).unwrap().id, "new");
        let tables = [sheet("old"), sheet("new")];
        assert_eq!(state.writable(&tables).unwrap().id, "new");
    }

    #[test]
    fn bulk_terms_preserve_spaces() {
        let rows = parse_entries(
            "  deep learning\t深度学习\n文本挖掘 => 文本分析",
            "synonym_map",
        )
        .unwrap();
        assert_eq!(rows[0]["source"], "deep learning");
        assert_eq!(rows[1]["target"], "文本分析");
        assert!(parse_entries("new", "standard_terms").is_err());
    }
}
