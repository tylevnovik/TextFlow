use super::*;
use shell::Confirm;
use std::time::{SystemTime, UNIX_EPOCH};
use textflow_core::ingest::*;
mod options;
pub(super) use options::source_detail;

impl Studio {
    pub(crate) fn confirm_import(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.lesson_needs_mapping() {
            self.map_form(w, cx);
            self.coach_field("body", w, cx);
            return;
        }
        let mut payload = match self.import.confirmation() {
            Ok(payload) => payload,
            Err(err) => {
                self.notice.attention(format!("{err:#}"));
                cx.notify();
                return;
            }
        };
        let Some(project) = self.project() else {
            return;
        };
        if self.teaching_project() {
            // File picker, paste and drop all commit through the same preview.
            // Keep that preview intact if the user declines to mix the corpora.
            payload["project_id"] = json!(project.id);
            let detail = format!(
                "「{}」已有 {} 篇文档。导入后，新资料可能和模拟数据一起参与分析。要单独分析自己的资料，请取消并按 Ctrl+N 新建项目。",
                clip(&project.name, 28),
                count(self.ws.corpus.len())
            );
            self.ask(
                Question::new("导入到教学示例？", detail, "追加到示例"),
                Confirm::Submit(Op::ImportProjectFiles, payload),
                w,
                cx,
            );
        } else {
            self.send(Op::ImportProjectFiles, payload, w, cx)
        }
    }

    pub(super) fn inspect(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.import.stale = true;
        let mut request = json!({"file_paths":self.import.paths,"import_template":self.import.template,"interactive":true});
        if !self.import.readers.is_empty() {
            request["readers"] = json!(self.import.readers);
        }
        self.send(Op::InspectSources, request, w, cx);
    }
    pub fn map_form(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let lesson = self.lesson_needs_mapping();
        let draft = &self.import.template;
        let build = &draft["text_build"];
        let available = rows(&self.import.preview["samples"])
            .iter()
            .flat_map(|s| rows(&s["fields"]))
            .map(string)
            .collect::<std::collections::BTreeSet<_>>();
        let mut form = vec![
            Item::note("识别到的原始列", available.iter().cloned().collect::<Vec<_>>().join("、")),
            Item::line("body", "正文列与拼接顺序", field_list(draft))
                .multi(98.)
                .required()
                .hint(if lesson {
                    "第一行填「标题」，第二行填「摘要」，再点「更新预览」。"
                } else {
                    "每行填写一个原始列名，或填写映射后的字段名，如 title、raw_text。只填一行即使用单一字段。"
                }),
            Item::line("delimiter", "字段分隔符", field(build,"delimiter").replace('\n',"\\n").replace('\t',"\\t"))
                .hint(if lesson { "本课用 \\n 让标题和摘要分行。" } else { "输入 \\n 换行，\\t 制表，留空则直接拼接。" }),
            Item::flag("skip_empty", "跳过空字段", build["skip_empty"] != false),
        ];
        for (i, rule) in mapping_slots(draft).into_iter().enumerate() {
            let current = field(&rule, "source_field");
            let target = field(&rule, "target_field");
            let mut options = vec![(String::new(), "不映射".into())];
            if !current.is_empty() && !available.contains(current) {
                options.push((
                    current.to_string(),
                    format!("{} · 模板列", clip(current, 21)),
                ));
            }
            options.extend(available.iter().map(|s| (s.clone(), clip(s, 30))));
            let title = match target {
                "source_type" => "来源类型",
                "extra_metadata" => "扩展元数据",
                _ => results::column_name(target),
            };
            let mut source = Item::pick(&format!("source-{i}"), title, current, options);
            if lesson && let Some(name) = crate::coach::lesson_column(target) {
                source = source.hint(format!("本课选「{name}」列。"));
            }
            form.push(source);
            let aliases = display(&rule["aliases"]);
            form.push(
                Item::flag(
                    &format!("required-{i}"),
                    "此列必填",
                    rule["required"] == true,
                )
                .hint(if aliases.is_empty() {
                    String::new()
                } else {
                    format!("原模板别名  {aliases}")
                }),
            );
        }
        self.show(
            Form::new("字段映射与正文", form)
                .detail(if lesson {
                    "本课还会核对编号、标题、年份和机构。更新预览不会写入项目。"
                } else {
                    "从文件列中选择每项元数据的来源。改选列名后清除该项的预设别名，避免误匹配。"
                })
                .commit("更新预览", |s, v, w, cx| {
                    s.import.template = revise(&s.import.template, &v)?;
                    s.inspect(w, cx);
                    Ok(())
                }),
            w,
            cx,
        )
    }

    pub(crate) fn save_import_config(
        &mut self,
        global: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = if global {
            "保存为通用导入模板"
        } else {
            "保存项目导入规格"
        };
        self.show(Form::new(title,vec![Item::line("name","名称",field(&self.import.template,"name")).required()])
            .detail(if global{"在其他项目中复用当前字段映射与拼接方式。"}else{"将配置和去重规则记录在当前项目。"})
            .commit("保存",move|s,v,w,cx|{
                let mut template=s.import.template.clone();
                template["name"]=v["name"].clone();
                if global{
                    let serial=SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
                    s.send(Op::SaveImportTemplate,json!({"name":v["name"],"template":template,"template_id":format!("import-{serial}")}),w,cx)
                }else{
                    template.as_object_mut().unwrap().remove("id");
                    template["dedupe_rules"]=json!({"key":"raw_hash"});
                    s.send(Op::SaveIngestionSpec,json!({"spec":template}),w,cx);
                }
                Ok(())
            }),w,cx);
    }
    pub fn import_template_form(&mut self, v: Value, w: &mut Window, cx: &mut Context<Self>) {
        let mut templates = rows(&v).to_vec();
        let mut labels = templates
            .iter()
            .enumerate()
            .map(|(i, r)| {
                (
                    i.to_string(),
                    format!("通用 · {}", clip(field(r, "name"), 20)),
                )
            })
            .collect::<Vec<_>>();
        if let Some(pr) = self.project() {
            for spec in &pr.ingestion_specs {
                labels.push((
                    templates.len().to_string(),
                    format!("项目 · {}", clip(field(spec, "name"), 20)),
                ));
                templates.push(spec.clone());
            }
        }
        if labels.is_empty() {
            self.notice.attention("尚未保存导入配置");
            return;
        }
        self.show(
            Form::new(
                "载入导入配置",
                vec![Item::pick("index", "模板或规格", "0", labels)],
            )
            .commit("加载并预览", move |s, v, w, cx| {
                let index = field(&v, "index").parse::<usize>()?;
                s.import.template = templates[index].clone();
                s.inspect(w, cx);
                Ok(())
            }),
            w,
            cx,
        );
    }

    pub fn import_page(&self, p: Palette, cx: &Context<Self>) -> Div {
        let samples = rows(&self.import.preview["samples"]);
        let Some(sample) = samples.get(self.import.file) else {
            return col().child(blank(Icon::Files, "请选择文件", "没有可预览的内容", p));
        };
        let wide = self.panel_width >= 825.;
        let template = &self.import.template;
        let body_fields = field_list(template).replace('\n', " + ");
        let first_fields = rows(&sample["examples"][0]["text_sources"])
            .iter()
            .map(string)
            .collect::<Vec<_>>()
            .join(" + ");
        let profile = field(template, "source_profile");
        let choices = self
            .ws
            .profiles
            .iter()
            .enumerate()
            .map(|(i, t)| Choice::new(field(t, "name"), t["source_profile"] == profile, i))
            .collect();
        let profile_menu = Picker::new(
            "source-profile",
            "来源",
            choices,
            cx.listener(|s, i: &usize, w, cx| {
                s.import.template = s.ws.profiles[*i].clone();
                s.inspect(w, cx)
            }),
        );
        let files = samples
            .iter()
            .enumerate()
            .map(|(i, src)| {
                let path = std::path::Path::new(field(src, "path"));
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                Choice::new(
                    format!(
                        "{}{}",
                        if src["error"].is_string() {
                            "需修正 · "
                        } else {
                            ""
                        },
                        clip(&name, if wide { 28 } else { 14 })
                    ),
                    i == self.import.file,
                    i,
                )
            })
            .collect();
        let menu = Picker::new(
            "source-file",
            "文件",
            files,
            cx.listener(|s, i: &usize, _, cx| {
                s.import.file = *i;
                reset(&s.aux);
                cx.notify()
            }),
        );
        let n = samples
            .iter()
            .filter_map(|s| s["count"].as_u64())
            .sum::<u64>();
        let short = self.height < 565.;
        let mut examples = col().p(px(if short { 5. } else { 16. })).gap(px(12.));
        let bad = samples.iter().position(|s| s["error"].is_string());
        let memory = &self.import.preview["memory"];
        // In a short window, put routine estimates under the first record.
        // Resource warnings and encoding errors must stay above the data.
        let mut estimate_after_first = None;
        if !self.import.stale
            && bad.is_none()
            && let Some(summary) = memory["summary"].as_str()
        {
            let color = if memory["tight"] == true {
                p.minus
            } else {
                muted(p)
            };
            let note = text(summary.to_owned(), 13., color)
                .flex_shrink_0()
                .line_height(px(20.));
            if short && memory["tight"] != true && !rows(&sample["examples"]).is_empty() {
                estimate_after_first = Some(note);
            } else {
                examples = examples.child(note);
            }
        }
        let can_adjust = sample["reader"].is_object();
        let fallback = sample["requested"]["encoding"] == "auto"
            && sample["reader"]["options"]["encoding"] == "gb18030";
        if fallback && !sample["error"].is_string() {
            examples = examples.child(
                text(
                    "已自动选择 GB18030。请核对中文，如有乱码可在「读取设置」指定编码。",
                    13.,
                    ink(p),
                )
                .line_height(px(20.)),
            );
        }
        let (caption, action, glyph) = if self.import.stale {
            (
                "上次预览已失效，请重新读取。".to_owned(),
                "重新预览",
                Icon::RefreshCw,
            )
        } else if bad.is_some() {
            let failed = samples.iter().filter(|s| s["error"].is_string()).count();
            (
                format!("{} 个文件中有 {failed} 个读取失败", samples.len()),
                "修正读取",
                Icon::Settings,
            )
        } else if self.lesson_needs_mapping() {
            (
                "练习需要把标题和摘要拼成正文。先调整映射，再确认导入。".to_owned(),
                "先设置正文",
                Icon::Settings,
            )
        } else {
            (
                format!(
                    "共 {} 个文件 · {} 行，自动跳过空正文和重复文本",
                    samples.len(),
                    count(n as usize)
                ),
                if self.teaching_project() {
                    "导入到示例"
                } else {
                    "确认导入"
                },
                Icon::Import,
            )
        };
        let file_index = self.import.file;
        for (i, example) in rows(&sample["examples"]).iter().enumerate() {
            let mapped = &example["mapped"];
            let missing = rows(&example["missing"]);
            let original = example["source"]
                .as_object()
                .map(|m| {
                    m.iter()
                        .map(|(k, v)| {
                            let label = match v.as_str() {
                                Some(s) => clip(s, 100).replace(['\n', '\r', '\t'], " "),
                                None => clip(&display(v), 100),
                            };
                            row()
                                .items_start()
                                .gap(px(10.))
                                .child(
                                    bold(clip(k, 24), 12., muted(p))
                                        .w(relative(0.33))
                                        .line_height(px(19.)),
                                )
                                .child(text(label, 13., ink(p)).flex_1().line_height(px(20.)))
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let source = col()
                .gap(px(if short { 3. } else { 7. }))
                .p(px(if short { 9. } else { 14. }))
                .rounded(px(12.))
                .bg(rgb(wash(p)))
                .child(bold(format!("第 {} 行  ·  原始字段", i + 1), 13., muted(p)))
                .children(original);
            let mapped_text = field(mapped, "raw_text");
            let mapped = col()
                .gap(px(if short { 4. } else { 9. }))
                .p(px(if short { 9. } else { 14. }))
                .child(
                    row()
                        .gap(px(7.))
                        .child(icon(Icon::FileText, 17., teal(p)))
                        .child(heading("导入后", p)),
                )
                .child(tiny(
                    format!(
                        "正文来源   {}",
                        rows(&example["text_sources"])
                            .iter()
                            .map(string)
                            .collect::<Vec<_>>()
                            .join(" + ")
                    ),
                    p,
                ))
                .when(!missing.is_empty(), |d| {
                    d.child(text(
                        format!("将跳过 · 缺少 {}", display(&example["missing"])),
                        13.,
                        p.minus,
                    ))
                })
                .when(mapped_text.is_empty(), |d| {
                    d.child(text("将跳过 · 正文为空", 13., p.minus))
                })
                .child(bold(clip(field(mapped, "title"), 112), 15., ink(p)).line_height(px(22.)))
                .child(
                    text(
                        format!(
                            "{}    {}",
                            string(&mapped["year"]),
                            clip(field(mapped, "institution"), 78)
                        ),
                        12.5,
                        muted(p),
                    )
                    .line_height(px(20.)),
                )
                .child(text(clip(mapped_text, 640), 13.5, ink(p)).line_height(px(21.)));
            examples = examples.child(
                paper(p).flex_shrink_0().child(
                    row()
                        .items_stretch()
                        .w_full()
                        .child(source.w(relative(0.43)))
                        .child(mapped.flex_1().when(i == 0, |d| {
                            self.orb_mark(d.relative(), coach::Subject::Reading)
                        })),
                ),
            );
            if let Some(note) = estimate_after_first.take() {
                examples = examples.child(note);
            }
        }
        if let Some(err) = sample["error"].as_str() {
            examples = examples.child(
                paper(p)
                    .p(px(18.))
                    .gap(px(10.))
                    .child(heading("暂时无法预览", p))
                    .child(text(clip(err, 450), 13., p.minus).line_height(px(22.)))
                    .child(
                        text(
                            "调整当前文件的读取设置，或修正源文件后重新预览。其他文件会保留。",
                            13.,
                            muted(p),
                        )
                        .line_height(px(20.)),
                    ),
            );
        } else if rows(&sample["examples"]).is_empty() {
            examples = examples.child(blank(
                Icon::FileSearch,
                "文件没有数据行",
                "请检查表头或选择其他文件。",
                p,
            ))
        }
        col()
            .flex_1()
            .px(px(16.))
            .py(px(if short { 9. } else { 16. }))
            .gap(px(if short { 5. } else { 9. }))
            .child(
                row()
                    .gap(px(8.))
                    .child(self.coach_frame(
                        "source-profile",
                        row().flex_shrink_0().child(profile_menu),
                        p,
                    ))
                    .child(overview::tutorial::probe(
                        "mapping",
                        button(
                            "mapping",
                            Icon::SlidersHorizontal,
                            "字段映射与正文",
                            false,
                            cx,
                        )
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.map_form(w, cx))),
                    ))
                    .child(gap())
                    .child(
                        mini("read-template", Icon::FolderOpen, "载入导入模板或规格", p)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.send(Op::ListImportTemplates, json!({}), w, cx)
                            })),
                    )
                    .child(
                        mini("save-template", Icon::BookCopy, "保存为通用导入模板", p)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| s.save_import_config(true, w, cx))),
                    )
                    .child(
                        mini("save-spec", Icon::Save, "保存项目导入规格", p)
                            .guided(self, p)
                            .on_click(
                                cx.listener(|s, _, w, cx| s.save_import_config(false, w, cx)),
                            ),
                    ),
            )
            .child(
                row()
                    .gap(px(10.))
                    .child(self.coach_frame("source-file", row().flex_shrink_0().child(menu), p))
                    .child(tiny(options::label(sample, wide), p).flex_1().min_w_0())
                    .when(can_adjust, |r| {
                        r.child(
                            row()
                                .flex_shrink_0()
                                .on_children_prepainted(|_bounds, _, _cx| {
                                    #[cfg(feature = "capture")]
                                    gpui_liquid_glass::capture::record(
                                        "source-options",
                                        &_bounds,
                                        _cx,
                                    )
                                })
                                .child(
                                    button("source-options", Icon::Settings, "读取设置", false, cx)
                                        .guided(self, p)
                                        .on_click(cx.listener(move |s, _, w, cx| {
                                            s.source_options_form(file_index, w, cx)
                                        })),
                                ),
                        )
                    }),
            )
            .when(
                !short
                    || first_fields.is_empty()
                    || first_fields != body_fields
                    || self.import.stale,
                |body| {
                    body.child(
                        row()
                            .gap(px(8.))
                            .px(px(10.))
                            .h(px(35.))
                            .rounded(px(10.))
                            .bg(tint(teal(p), 18))
                            .child(icon(Icon::Layers, 15., teal(p)))
                            .child(bold("正文模板", 12.5, teal(p)))
                            .child(text(body_fields.clone(), 13., ink(p)).truncate())
                            .when(
                                !first_fields.is_empty() && first_fields != body_fields,
                                |r| {
                                    r.child(icon(Icon::ArrowRight, 14., teal(p)))
                                        .child(bold("首条实际", 12.5, teal(p)).flex_shrink_0())
                                        .child(text(first_fields, 13., ink(p)).truncate())
                                },
                            ),
                    )
                },
            )
            .child(scroll("import-preview", &self.aux, examples))
            .child(
                row()
                    .flex_shrink_0()
                    .gap(px(12.))
                    .child(tiny(caption, p).flex_1().min_w_0())
                    .child(
                        row()
                            .flex_shrink_0()
                            .on_children_prepainted(|_bounds, _, _cx| {
                                #[cfg(feature = "capture")]
                                gpui_liquid_glass::capture::record("confirm-import", &_bounds, _cx)
                            })
                            .child(
                                button("confirm-import", glyph, action, true, cx)
                                    .guided(self, p)
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        if s.import.stale {
                                            s.inspect(w, cx)
                                        } else if let Some(i) = bad {
                                            s.import.file = i;
                                            reset(&s.aux);
                                            s.source_options_form(i, w, cx)
                                        } else {
                                            s.confirm_import(w, cx)
                                        }
                                    })),
                            ),
                    ),
            )
    }
}
