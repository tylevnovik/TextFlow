use super::*;
use crate::forms::FieldRole;
use shell::Confirm;
use std::time::{SystemTime, UNIX_EPOCH};
use textflow_core::ingest::*;
mod options;
mod plans;
pub(super) use options::{source_detail, source_fields};
pub(super) use plans::{conflicts, issue_text, source_summary};

// A recognizable column name alone doesn't imply the row has usable text.
fn has_body_candidate(fields: &[Value], row: &Value) -> bool {
    fields.iter().filter_map(Value::as_str).any(|key| {
        row["source"]
            .get(key)
            .is_some_and(|value| !value.is_null() && !string(value).trim().is_empty())
    })
}

impl Studio {
    pub(crate) fn confirm_import(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.import.stale
            && let Some(i) = self.import.blocked_file()
        {
            self.resolve_import(i, w, cx);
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
        if !self.ws.corpus.is_empty() {
            // File picker, paste and drop all commit through the same preview.
            // Keep that preview intact if the user declines to mix the corpora.
            payload["project_id"] = json!(project.id);
            let detail = format!(
                "「{}」已有 {} 篇文档。新文档会追加到同一语料库。若要单独分析，请取消并按 Ctrl+N 新建项目。",
                clip(&project.name, 28),
                count(self.ws.corpus.len())
            );
            self.ask(
                Question::new("追加到当前项目？", detail, "确认追加"),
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
        let request = self.import.inspect_request();
        self.send(Op::InspectSources, request, w, cx);
    }
    pub(crate) fn resolve_import(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.import.select_file(index);
        reset(&self.aux);
        let sample = &self.import.preview["samples"][index];
        if sample["error"].is_string() || sample["count"] == 0 {
            self.source_options_form(index, w, cx);
        } else if plans::number(&sample["plans"]["none"], "kept") > 0 {
            self.import_decisions(w, cx);
        } else if !rows(&sample["fields"]).is_empty()
            && plans::number(self.import.plan(index), "missing") == 0
        {
            let suggested = self.import.suggestion(index);
            let mut options = Vec::new();
            let default = if let Some(next) = &suggested {
                let body = field_list(next).replace('\n', " + ");
                options.push((
                    "suggestion".to_owned(),
                    format!("建议 · {}", clip(&body, 28)),
                ));
                "suggestion"
            } else {
                options.push((String::new(), "请选择正文列".to_owned()));
                ""
            };
            let headers = rows(&sample["fields"]).to_vec();
            for (j, k) in headers.iter().enumerate() {
                let example = rows(&sample["examples"])
                    .iter()
                    .map(|row| string(&row["source"][string(k)]))
                    .find(|s| !s.trim().is_empty())
                    .unwrap_or_default();
                options.push((
                    j.to_string(),
                    format!("{} · {}", clip(&string(k), 14), clip(&example, 22)),
                ));
            }
            let title = format!("选择正文列 · {}", clip(plans::name(sample), 30));
            let mut items = vec![
                Item::pick("column", "正文来源", default, options)
                    .expandable()
                    .required(),
            ];
            if let Some(next) = &suggested {
                items.push(Item::note(
                    "选择建议时一并匹配",
                    plans::metadata(next, sample),
                ));
            }
            self.show(
                Form::new(title, items).with_role(forms::FormRole::PickBody)
                    .detail("也可只选一个原始列替换正文。该列为空时跳过该行，不用别名补入。其他文件的映射会保留。")
                    .commit("更新预览", move |s, v, w, cx| {
                        let selected = field(&v, "column");
                        if let Some(next) = suggested.as_ref().filter(|_| selected == "suggestion")
                        {
                            s.import.template.clone_from(next);
                        } else {
                            let key = selected
                                .parse::<usize>()
                                .ok()
                                .and_then(|i| headers.get(i)?.as_str())
                                .ok_or_else(|| anyhow::anyhow!("请选择正文列"))?;
                            select_body_column(&mut s.import.template, key, false);
                        }
                        s.inspect(w, cx);
                        Ok(())
                    }),
                w,
                cx,
            );
        } else {
            self.map_form(w, cx);
        }
    }
    fn import_decisions(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let mode = self.import.mode();
        let mut items = vec![
            plans::policy_field(&self.import),
            Item::note("按原始列分组 · 全部文件", self.import.review_summary()),
        ];
        for (i, sample) in rows(&self.import.preview["samples"]).iter().enumerate() {
            if sample["error"].is_string() {
                continue;
            }
            let details = conflicts(self.import.plan(i))
                .map(issue_text)
                .collect::<Vec<_>>();
            if !details.is_empty() {
                items.push(Item::note(
                    &format!("{} · 当前预览", plans::name(sample)),
                    details.join("\n"),
                ));
            }
        }
        self.show(Form::new("核对导入结果",items)
            .detail(format!("当前{}。每份文件各列前 10 条跳过和改号记录，确认导入后在来源文件中查看完整记录。",mode.label()))
            .commit("应用去重方式",|s,v,_,cx|{
                if let Some(mode)=DedupMode::ALL.into_iter().find(|m|m.key()==field(&v,"dedupe")){
                    s.import.set_mode(mode);
                }
                reset(&s.aux);
                cx.notify();
                Ok(())
            }),w,cx);
    }
    fn exclude_file(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let name = plans::name(&self.import.preview["samples"][index]);
        self.show(
            Form::new("从本批移除文件", vec![Item::note("本次排除", name)])
                .detail("其余文件将保留现有映射并重新核对。原始文件不会被删除。")
                .commit("移出本批", move |s, _, w, cx| {
                    s.import.exclude(index);
                    s.inspect(w, cx);
                    Ok(())
                }),
            w,
            cx,
        )
    }

    pub fn map_form(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let draft = &self.import.template;
        let build = &draft["text_build"];
        let samples = rows(&self.import.preview["samples"]);
        let sample = &self.import.preview["samples"][self.import.file];
        let headers = rows(&sample["fields"]).to_vec();
        let available = headers
            .iter()
            .map(string)
            .collect::<std::collections::BTreeSet<_>>();
        let mut form = vec![
            Item::fact(FieldRole::SourceColumns, "识别到的原始列", available.iter().cloned().collect::<Vec<_>>().join("、")),
            Item::line("body", "正文列与拼接顺序", field_list(draft))
                .multi(98.)
                .required()
                .hint(format!("{}。每行填一个列名，按从上到下的顺序拼成正文。填写文件里的列名时，就取这一列的内容，空白也保留为空。其他名称按模板查找对应列。", plans::body_policy(draft))),
            Item::line("delimiter", "字段分隔符", field(build,"delimiter").replace('\n',"\\n").replace('\t',"\\t"))
                .hint("输入 \\n 换行，\\t 制表，留空则直接拼接。"),
            Item::flag("skip_empty", "跳过空字段", build["skip_empty"] != false),
        ];
        form.push(plans::policy_field(&self.import));
        let matching = samples
            .iter()
            .filter(|s| s["fields"] == sample["fields"])
            .count();
        if matching > 1 && !available.is_empty() {
            form.push(Item::flag(
                "matching",
                &format!("将映射应用到列名和顺序相同的 {matching} 份文件"),
                false,
            ));
        }
        for (i, rule) in mapping_slots(draft).into_iter().enumerate() {
            let current = field(&rule, "source_field");
            let target = field(&rule, "target_field");
            let current = if target == "title"
                && current.is_empty()
                && build["implicit_title"] != false
                && available.contains("title")
            {
                "title"
            } else {
                current
            };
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
            let role = if target == "id" {
                FieldRole::DocumentId
            } else {
                FieldRole::column(target)
            };
            let picker = Item::pick(&format!("source-{i}"), title, current, options)
                .with_field(role)
                .expandable();
            form.push(if target == "title" {
                picker
                    .hint("不映射时用文件名显示。要从正文排除标题，还需从上方正文列表删掉标题列。")
            } else {
                picker
            });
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
            Form::new("字段映射与正文", form).with_role(forms::FormRole::Mapping)
                .detail(
                    format!("当前文件「{}」。调整正文列的行序即可改变拼接顺序。改选元数据列会清除该项的预设别名。",clip(plans::name(sample),25)),
                )
                .commit("更新预览", move |s, v, w, cx| {
                    s.import.template = revise_with_columns(&s.import.template, &v, &headers)?;
                    if let Some(mode)=DedupMode::ALL.into_iter().find(|m|m.key()==field(&v,"dedupe"))
                        && mode!=s.import.mode() {
                        s.import.set_mode(mode);
                    }
                    if v["matching"]==true {s.import.apply_matching();}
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
            .with_role(if global {
                forms::FormRole::SaveMapping
            } else {
                forms::FormRole::SaveSpec
            })
            .commit("保存",move|s,v,w,cx|{
                let mut template=s.import.template.clone();
                template["name"]=v["name"].clone();
                if global{
                    let serial=SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
                    s.send(Op::SaveImportTemplate,json!({"name":v["name"],"template":template,"template_id":format!("import-{serial}")}),w,cx)
                }else{
                    template.as_object_mut().unwrap().remove("id");
                    s.import.mode().apply(&mut template);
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
            .with_role(forms::FormRole::LoadMapping)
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

    // Reading the available suggestion must never replace the current draft.
    pub(crate) fn import_suggestion(&self) -> Option<Value> {
        let sample = self.import.preview["samples"].get(self.import.file)?;
        if self.import.stale || sample["error"].is_string() || sample["count"] == 0 {
            return None;
        }
        let next = self.import.suggestion(self.import.file)?;
        let template = &self.import.template;
        let zero = plans::number(&sample["plans"]["none"], "kept") == 0;
        let preset = || {
            self.ws.profiles.iter().any(|p| {
                p["text_build"] == template["text_build"]
                    && p["field_mappings"] == template["field_mappings"]
            })
        };
        if zero || (next["field_mappings"] != template["field_mappings"] && preset()) {
            return Some(next);
        }
        plans::metadata_only(template, &next, sample)
    }

    /// A template mismatch is still a decision to make. Only describe it as
    /// such if the proposed columns contain text and no required field failed.
    pub(crate) fn pending_body_columns(&self, suggestion: Option<&Value>) -> Vec<Value> {
        let Some(suggestion) = suggestion else {
            return Vec::new();
        };
        let index = self.import.file;
        let sample = &self.import.preview["samples"][index];
        if plans::number(&sample["plans"]["none"], "kept") != 0
            || plans::number(self.import.plan(index), "missing") != 0
        {
            return Vec::new();
        }
        let fields = rows(&suggestion["text_build"]["fields"]);
        if rows(&sample["examples"])
            .iter()
            .any(|row| has_body_candidate(fields, row))
        {
            return fields.to_vec();
        }
        Vec::new()
    }

    pub fn import_page(&self, p: Palette, cx: &Context<Self>) -> Div {
        let samples = rows(&self.import.preview["samples"]);
        let Some(sample) = samples.get(self.import.file) else {
            return col().child(blank(Icon::Files, "请选择文件", "没有可预览的内容", p));
        };
        let wide = self.panel_width >= 825.;
        let template = &self.import.template;
        let body_fields = field_list(template).replace('\n', " + ");
        let first_fields = options::source_fields(sample, &sample["examples"][0]);
        let txt_body = options::is_text(sample) && !first_fields.is_empty() && !self.import.stale;
        let profile = field(template, "source_profile");
        let mut choices = self
            .ws
            .profiles
            .iter()
            .enumerate()
            .map(|(i, t)| Choice::new(field(t, "name"), t["source_profile"] == profile, Some(i)))
            .collect::<Vec<_>>();
        // Project templates need not be one of the global presets. Display
        // their actual name, never a blank source or a different preset.
        if !self
            .ws
            .profiles
            .iter()
            .any(|t| t["source_profile"] == profile)
        {
            let name = field(template, "name").trim();
            choices.push(Choice::new(
                if name.is_empty() {
                    "自定义配置".to_owned()
                } else {
                    clip(name, 16)
                },
                true,
                None,
            ));
        }
        let profile_menu = Picker::new(
            "source-profile",
            "来源",
            choices,
            cx.listener(|s, i: &Option<usize>, w, cx| {
                let Some(i) = i else {
                    return;
                };
                let mode = s.import.mode();
                s.import.template = s.ws.profiles[*i].clone();
                if s.import.mode() != mode {
                    s.import.set_mode(mode);
                }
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
                            "需修正 · ".into()
                        } else if samples.len() > 1 {
                            let plan = self.import.plan(i);
                            format!("{}/{} 行 · ", plans::number(plan, "kept"), src["count"])
                        } else {
                            String::new()
                        },
                        clip(&name, if wide { 26 } else { 12 })
                    ),
                    i == self.import.file,
                    i,
                )
            })
            .collect();
        let menu = Picker::new(
            "source-file",
            if samples.len() > 1 {
                format!("{} 份", samples.len())
            } else {
                "文件".to_string()
            },
            files,
            cx.listener(|s, i: &usize, _, cx| {
                s.import.select_file(*i);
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
        let bad = self.import.blocked_file();
        let mode = self.import.mode();
        let file_index = self.import.file;
        let plan = self.import.plan(file_index);
        let has_issues = plans::number(plan, "skipped") + plans::number(plan, "renamed") > 0;
        let suggested = self.import_suggestion();
        let candidates = self.pending_body_columns(suggested.as_ref());
        let pending_body = !candidates.is_empty();
        if let Some(next) = suggested {
            let body = field_list(&next).replace('\n', " + ");
            let supplementary = next["text_build"] == template["text_build"] && !pending_body;
            let (heading, caption, example) = if supplementary {
                let changes = plans::metadata_changes(template, &next);
                (
                    "还可以保留这些信息".to_owned(),
                    "补充映射",
                    format!(
                        "{changes}。点「补充映射」可预览这些信息。正文仍取自「{}」。",
                        clip(&body, 30)
                    ),
                )
            } else {
                (
                    format!("建议正文 · {}", clip(&body, 30)),
                    "使用建议",
                    plans::excerpt(&next, sample),
                )
            };
            examples = examples.child(
                paper(p)
                    .p(px(9.))
                    .gap(px(4.))
                    .flex_shrink_0()
                    .child(
                        row()
                            .gap(px(6.))
                            .child(bold(heading, 14., ink(p)).truncate().flex_1())
                            .child(overview::tutorial::probe(
                                "import-suggest",
                                link("import-suggest", caption, p).guided(self, p).on_click(
                                    cx.listener(move |s, _, w, cx| {
                                        s.import.template.clone_from(&next);
                                        s.inspect(w, cx);
                                    }),
                                ),
                            )),
                    )
                    .child(text(example, 14., ink(p)).line_height(px(21.)))
                    .when(self.orb_on_page(), |d| self.orb_exclusion(d.relative())),
            );
        }
        if !self.import.stale
            && !sample["error"].is_string()
            && !pending_body
            && (has_issues
                || samples.len() > 1
                || (mode == DedupMode::Id && plans::number(plan, "generated") > 0))
        {
            examples = examples.child(
                text(
                    if let Some(reason) =
                        conflicts(plan).find(|issue| issue["reason"] == "missing_required_fields")
                        && plans::number(plan, "kept") == 0
                    {
                        format!(
                            "缺少必填列 {}。请在「字段映射与正文」核对必填项，或切换「来源」。",
                            clip(&display(&reason["missing_fields"]), 38)
                        )
                    } else {
                        format!("{} · {}", mode.label(), plans::summary(plan))
                    },
                    13.,
                    if has_issues { p.minus } else { ink(p) },
                )
                .line_height(px(19.))
                .flex_shrink_0(),
            );
        }
        if !self.import.stale
            && let Some(excerpt) = plan["first_kept"]["excerpt"].as_str()
        {
            examples = examples.child(
                text(
                    format!(
                        "首条可导入记录在第 {} 行 · {}",
                        plan["first_kept"]["row"], excerpt
                    ),
                    13.,
                    ink(p),
                )
                .line_height(px(20.))
                .flex_shrink_0(),
            );
        }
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
        if can_adjust
            && !self.import.stale
            && !sample["error"].is_string()
            && let Some(note) = options::reading_note(sample)
        {
            examples = examples.child(text(note, 13., ink(p)).line_height(px(20.)).flex_shrink_0());
        }
        let (caption, action, glyph) = if self.import.stale {
            (
                "上次预览已失效，请重新读取。".to_owned(),
                "重新预览",
                Icon::RefreshCw,
            )
        } else if let Some(i) = bad {
            let failed = &samples[i];
            let title = clip(plans::name(failed), 18);
            if failed["error"].is_string() || failed["count"] == 0 {
                (
                    format!("请检查「{title}」的读取设置"),
                    "修正读取",
                    Icon::Settings,
                )
            } else if plans::number(&failed["plans"]["none"], "kept") > 0 {
                (
                    format!("「{title}」全部重复"),
                    "调整去重",
                    Icon::SlidersHorizontal,
                )
            } else if pending_body && i == file_index {
                (
                    format!("已读 {} 行 · 待选正文列", failed["count"]),
                    "选择正文列",
                    Icon::FileText,
                )
            } else {
                (
                    format!("「{title}」无有效正文"),
                    "选择正文列",
                    Icon::FileText,
                )
            }
        } else {
            let kept = self.import.total(mode);
            (
                format!(
                    "整批 {n} 行 · 导入 {} 篇，跳过 {} 行",
                    count(kept),
                    count((n as usize).saturating_sub(kept))
                ),
                "确认导入",
                Icon::Import,
            )
        };
        let choices = DedupMode::ALL.into_iter().map(|choice| {
            let brief = match choice {
                DedupMode::Text => "正文",
                DedupMode::Id => "编号",
                DedupMode::Rows => "独立行",
            };
            let label = if wide { choice.label() } else { brief };
            let caption = if pending_body && samples.len() == 1 {
                label.to_owned()
            } else {
                format!("{label} {}", self.import.total(choice))
            };
            (caption, mode == choice, choice)
        });
        let modes = Tabs::segments(
            "import-dedupe",
            p,
            choices,
            false,
            cx.listener(|s, choice: &DedupMode, _, cx| {
                s.import.set_mode(*choice);
                reset(&s.aux);
                cx.notify();
            }),
        )
        .disabled(self.import.stale);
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
                            let key = k.clone();
                            row()
                                .items_start()
                                .gap(px(10.))
                                .child(
                                    bold(clip(k, 24), 12., teal(p))
                                        .w(relative(0.33))
                                        .line_height(px(19.))
                                        .id(SharedString::from(format!("body-{i}-{k}")))
                                        .cursor_pointer()
                                        .hover(|d| d.underline())
                                        .tooltip(|w, cx| {
                                            Tooltip::new(
                                                "点击列名加入正文，再到「字段映射与正文」调整顺序",
                                            )
                                            .build(w, cx)
                                        })
                                        .on_click(cx.listener(move |s, _, w, cx| {
                                            s.import.add_body(&key);
                                            s.inspect(w, cx);
                                        })),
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
                .child(bold(
                    format!("第 {} 行  ·  点列名加入正文", i + 1),
                    13.,
                    muted(p),
                ))
                .children(original);
            let mapped_text = field(mapped, "raw_text");
            let mapped = if mapped_text.is_empty() && has_body_candidate(&candidates, example) {
                col()
                    .gap(px(9.))
                    .p(px(if short { 9. } else { 14. }))
                    .child(heading("待选正文列", p))
                    .child(
                        text(
                            "当前模板没有匹配到正文。点「使用建议」更新预览，或在「字段映射与正文」自行选列。核对后再确认导入。",
                            13.,
                            ink(p),
                        )
                        .line_height(px(21.)),
                    )
            } else {
                col()
                    .gap(px(if short { 4. } else { 9. }))
                    .p(px(if short { 9. } else { 14. }))
                    .child(
                        row()
                            .gap(px(7.))
                            .child(icon(Icon::FileText, 17., teal(p)))
                            .child(heading("导入后", p))
                            .when(
                                mapped["extra_metadata"]["_title_origin"] == "filename",
                                |d| d.child(tiny("显示名取自文件名", p)),
                            ),
                    )
                    .child(tiny(
                        format!("正文来源   {}", options::source_fields(sample, example)),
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
                    .when_some(
                        conflicts(plan)
                            .find(|v| v["row"] == i + 1 && v["retained_doc_id"].is_string()),
                        |d, item| {
                            d.child(text(issue_text(item), 13., p.minus).line_height(px(19.)))
                        },
                    )
                    .child(
                        bold(clip(field(mapped, "title"), 112), 15., ink(p)).line_height(px(22.)),
                    )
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
                    .child(text(clip(mapped_text, 640), 13.5, ink(p)).line_height(px(21.)))
            };
            examples = examples.child(
                paper(p).flex_shrink_0().child(
                    row()
                        .items_stretch()
                        .w_full()
                        .child(self.orb_subregion(source.w(relative(0.43)), "import-columns"))
                        .child(self.orb_subregion(
                            mapped.flex_1().when(i == 0, |d| {
                                self.orb_mark(d.relative(), coach::Subject::Reading)
                            }),
                            "import-body",
                        )),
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
                    )
                    .map(|d| self.orb_region(d.relative(), "import-source")),
            )
            .child(
                row()
                    .gap(px(10.))
                    .child(self.coach_frame("source-file", row().flex_shrink_0().child(menu), p))
                    .child(tiny(options::label(sample, wide), p).flex_1().min_w_0())
                    .when(samples.len() > 1, |r| {
                        r.child(
                            link("exclude-source", "移出本批", p)
                                .guided(self, p)
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.exclude_file(file_index, w, cx)
                                })),
                        )
                    })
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
                    })
                    .map(|d| self.orb_region(d.relative(), "import-reading")),
            )
            .when(
                !short
                    || first_fields.is_empty()
                    || (!txt_body && first_fields != body_fields)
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
                            .child(bold(
                                if pending_body {
                                    "未匹配的正文模板"
                                } else if txt_body {
                                    "首条正文取自"
                                } else {
                                    "正文模板"
                                },
                                12.5,
                                teal(p),
                            ))
                            .child(
                                text(
                                    if txt_body {
                                        first_fields.clone()
                                    } else {
                                        body_fields.clone()
                                    },
                                    13.,
                                    ink(p),
                                )
                                .truncate(),
                            )
                            .when(
                                !txt_body
                                    && !first_fields.is_empty()
                                    && first_fields != body_fields,
                                |r| {
                                    r.child(icon(Icon::ArrowRight, 14., teal(p)))
                                        .child(bold("首条实际", 12.5, teal(p)).flex_shrink_0())
                                        .child(text(first_fields, 13., ink(p)).truncate())
                                },
                            ),
                    )
                },
            )
            .child(self.orb_region(
                scroll("import-preview", &self.aux, examples),
                "import-fields",
            ))
            .child(
                row()
                    .flex_shrink_0()
                    .gap(px(if wide { 10. } else { 5. }))
                    .when(wide && samples.len() > 1, |d| d.child(tiny("整批保留", p)))
                    .child(self.orb_mark(
                        overview::tutorial::probe("import-dedupe", modes).relative(),
                        coach::Subject::Control("import-dedupe".into()),
                    ))
                    .child(
                        mini(
                            "import-review",
                            Icon::ListChecks,
                            "查看每份文件的保留数、跳过和编号冲突",
                            p,
                        )
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.import_decisions(w, cx))),
                    )
                    .child(
                        text(
                            caption,
                            12.,
                            if bad.is_some() && !(pending_body && bad == Some(file_index)) {
                                p.minus
                            } else {
                                muted(p)
                            },
                        )
                        .line_height(px(18.))
                        .truncate()
                        .flex_1()
                        .min_w_0()
                        .map(|d| self.orb_mark(d.relative(), coach::Subject::Number)),
                    )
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
                                            s.resolve_import(i, w, cx)
                                        } else {
                                            s.confirm_import(w, cx)
                                        }
                                    })),
                            ),
                    )
                    .map(|d| self.orb_region(d.relative(), "import-confirm-zone")),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{has_body_candidate, json};

    #[test]
    fn pending_body_only_replaces_empty_text_errors_for_rows_with_usable_suggestions() {
        let fields = [json!("标题"), json!("摘要")];
        for source in [
            json!({"标题":"", "摘要":"  "}),
            json!({"标题":null, "摘要":null}),
            json!({"内容":"另一列"}),
        ] {
            assert!(!has_body_candidate(&fields, &json!({"source":source})));
        }
        let row = json!({"source":{"标题":"", "摘要":"第二列有内容"}});
        assert!(has_body_candidate(&fields, &row));
        assert!(!has_body_candidate(&[], &row));
    }
}
