//! Guided graph edits. The workspace owns the catalog and the compiler
//! validates the complete draft before it enters the undo stack.
use super::*;
use anyhow::{Context as _, Result};
use textflow_core::semantic::{Backend, ClassificationSource, backend_choices, backend_label};
use textflow_models::{State, Task as ModelTask};
use workflow::{Preset, SemanticTemplate};

// Reuse the node catalog for labels, defaults, choices and validation.
// The read preset combines two nodes that both have a min_confidence field.
fn tuning_fields(preset: Preset) -> &'static [(&'static str, &'static str)] {
    match preset {
        Preset::Map => &[
            ("semantic_clusters", "cluster_k"),
            ("semantic_clusters", "cluster_iterations"),
            ("semantic_topics", "min_topic_size"),
            ("semantic_topics", "topic_terms"),
            ("semantic_projection", "projection"),
            ("semantic_projection", "projection_iterations"),
        ],
        Preset::Search => &[
            ("semantic_embedding", "top_k"),
            ("semantic_search", "search_min_similarity"),
            ("semantic_search", "search_limit"),
            ("semantic_rerank", "rerank_limit"),
            ("semantic_search", "bm25_k1"),
            ("semantic_search", "bm25_b"),
            ("semantic_search", "rrf_constant"),
            ("semantic_search", "semantic_weight"),
            ("semantic_search", "lexical_weight"),
        ],
        Preset::Compare => &[
            ("semantic_embedding", "top_k"),
            ("semantic_neighbors", "min_similarity"),
            ("semantic_neighbors", "neighbor_limit"),
            ("semantic_duplicates", "duplicate_threshold"),
            ("semantic_duplicates", "duplicate_limit"),
        ],
        Preset::Read => &[
            ("semantic_sentiment", "min_confidence"),
            ("semantic_sentiment", "input_source"),
            ("semantic_sentiment", "classification_unit"),
            ("semantic_sentiment", "min_margin"),
            ("semantic_ner", "min_confidence"),
            ("semantic_ner", "entity_types"),
        ],
        Preset::Classify => &[
            ("semantic_zero_shot", "min_confidence"),
            ("semantic_zero_shot", "input_source"),
            ("semantic_zero_shot", "classification_unit"),
            ("semantic_zero_shot", "min_margin"),
        ],
        Preset::Stance => &[
            ("semantic_stance", "min_confidence"),
            ("semantic_stance", "input_source"),
            ("semantic_stance", "classification_unit"),
            ("semantic_stance", "min_margin"),
        ],
        _ => &[],
    }
}

fn tuning_key(kind: &str, key: &str) -> String {
    if key == "min_confidence" {
        format!("{}_{key}", kind.trim_start_matches("semantic_"))
    } else {
        key.to_owned()
    }
}

fn fusion_parameter(key: &str) -> bool {
    matches!(
        key,
        "bm25_k1" | "bm25_b" | "rrf_constant" | "semantic_weight" | "lexical_weight"
    )
}

fn template_field_active(fields: &[Item], key: &str, existing: &[String]) -> bool {
    let get = |name: &str| {
        fields
            .iter()
            .find(|item| item.key == name)
            .map(|item| item.value.as_str())
    };
    match key {
        name if name.starts_with("input_preview_") => {
            get("input_source") == name.strip_prefix("input_preview_")
        }
        "model" | "backend" | "unit" | "top_k" => {
            !existing.iter().any(|id| Some(id.as_str()) == get("source"))
        }
        "rerank_limit" => get("rerank") == Some("true"),
        key if fusion_parameter(key) => get("hybrid") == Some("true"),
        "mmr_lambda" => get("mmr") == Some("true"),
        _ => true,
    }
}

// Use the same input selection as Compute. Keep the wizard bounded even
// when the first imported document is a book, and label this as a sample.
fn input_previews(doc: Option<&Value>) -> Vec<Item> {
    let Some(doc) = doc else {
        return vec![Item::note(
            "输入预览",
            "请先导入语料。分类将读取这里选择的文档字段。",
        )];
    };
    let raw = field(doc, "raw_text");
    let title = field(doc, "title");
    [
        ("original", ClassificationSource::Original),
        ("body", ClassificationSource::Body),
        ("title", ClassificationSource::Title),
    ]
    .into_iter()
    .map(|(id, source)| {
        let text = source.input(title, raw);
        let preview = if text.is_empty() {
            "输入为空，运行时会跳过本篇。".to_owned()
        } else {
            clip(text, 160)
        };
        let mut item = Item::note(
            "语料首篇输入示例",
            format!(
                "{} · {}\n{preview}",
                clip(field(doc, "doc_id"), 24),
                source.description(title, raw)
            ),
        );
        item.key = format!("input_preview_{id}");
        item
    })
    .collect()
}

fn backend_field(preset: Preset, existing: bool, preferred: Backend) -> Item {
    let choices = backend_choices(preset != Preset::Read);
    let supported = choices.iter().any(|&(key, _)| key == preferred.name());
    let initial = if supported { preferred } else { Backend::Rten };
    let field = Item::pick(
        "backend",
        if existing {
            "新建时的引擎"
        } else {
            "推理引擎"
        },
        initial.name(),
        choices
            .into_iter()
            .map(|(key, label)| (key.to_owned(), label.to_owned()))
            .collect(),
    );
    if !supported {
        return field.hint(format!(
            "此方案不支持「{}」，已预选 RTen CPU。可在这里另选引擎，默认设置保持不变。",
            backend_label(preferred.name())
        ));
    }
    field.choice_hint(|key| {
        crate::preferences::backend_note(Backend::parse(key).unwrap_or_default())
    })
}

fn presets() -> Vec<forms::Card> {
    vec![
        ("map", "主题地图", "语义聚类、主题词和二维分布", Icon::Map),
        (
            "search",
            "语义检索",
            "自然语言搜索与相关性重排",
            Icon::Search,
        ),
        (
            "compare",
            "查重与近邻",
            "列出相似文本，保留全部原文",
            Icon::BookCopy,
        ),
        (
            "phrases",
            "关键词",
            "KeyBERT、EmbedRank 与去冗余",
            Icon::TextSearch,
        ),
        (
            "research",
            "研究趋势",
            "新颖度、论文专利关联与演化",
            Icon::ChartNoAxesCombined,
        ),
        (
            "read",
            "情感与实体",
            "正负倾向、人名、地名与机构",
            Icon::FileText,
        ),
        (
            "classify",
            "自定义分类",
            "提供候选标签，无需训练",
            Icon::Layers,
        ),
        (
            "stance",
            "立场识别",
            "判断文本对指定观点的态度",
            Icon::ListChecks,
        ),
        (
            "vectors",
            "导出文本向量",
            "按文档、段落或句子计算",
            Icon::Database,
        ),
        (
            "models",
            "模型中心",
            "查看内置模型、校验和离线导入",
            Icon::Box,
        ),
    ]
}

impl Studio {
    pub fn semantic_picker(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.show(
            Form::new(
                "语义分析",
                vec![Item::cards("preset", "选择任务", "map", presets())],
            )
            .with_role(forms::FormRole::SemanticTask)
            .detail("计算在本机完成。先选择任务，再确认输入和模型。")
            .commit("下一步", |s, v, w, cx| {
                let key = field(&v, "preset");
                if key == "models" {
                    s.open_models(w, cx);
                    return Ok(());
                }
                s.semantic_setup(key, w, cx)
            }),
            w,
            cx,
        )
    }
    fn semantic_model_label(&self, m: &textflow_models::Model) -> String {
        let state = match self.model_state(&m.id) {
            State::Ready if self.bundled_model(&m.id) => "内置",
            State::Ready => "已就绪",
            State::Corrupt if self.bundled_model(&m.id) => "内置异常",
            State::Corrupt => "需修复",
            State::Missing => {
                return format!("{} · 未安装 · {:.0} MB", m.name, m.bytes() as f64 / 1e6);
            }
        };
        format!("{} · {state}", m.name)
    }
    pub fn semantic_model_list(&self, ids: &[String]) -> String {
        ids.iter()
            .filter_map(|id| textflow_models::model(id).ok())
            .map(|m| self.semantic_model_label(m))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn semantic_setup(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let preset: Preset = serde_json::from_value(json!(key))?;
        let choices = presets();
        let (_, title, _, _) = choices
            .iter()
            .find(|p| p.0 == key)
            .context("未知分析任务")?;
        let draft = &self.graph.draft;
        let nodes = draft.semantic_inputs(preset);
        let first = nodes
            .iter()
            .find(|n| n.node_id == self.graph.selected)
            .or_else(|| nodes.first())
            .context("请先给工作流添加语料输入节点。")?;
        let reusable = nodes
            .iter()
            .filter(|n| n.node_type == "semantic_embedding")
            .map(|n| n.node_id.clone())
            .collect::<Vec<_>>();
        let existing = !reusable.is_empty();
        let mut items = vec![
            Item::pick(
                "source",
                "接入位置",
                &first.node_id,
                nodes
                    .iter()
                    .map(|n| {
                        let label = if n.node_type == "semantic_embedding" {
                            format!("复用 · {}", n.label)
                        } else {
                            n.label.clone()
                        };
                        (n.node_id.clone(), clip(&label, 23))
                    })
                    .collect(),
            )
            .hint(if !preset.vectors() {
                "接入位置决定参与文档。模型读取下方所选字段，不读取过滤词项或文本向量。"
            } else if existing {
                "复用已有向量时沿用原节点的参数。选择分词或词项节点即可新建向量。"
            } else if !matches!(
                first.node_type.as_str(),
                "tokenize" | "apply_dictionary_rules" | "filter_terms"
            ) {
                "会自动接入分词节点，保留原文和词项。"
            } else {
                "分析使用原文。可在文本向量节点切换为标题与正文或过滤后的词项。"
            }),
        ];
        if preset.vectors() {
            let catalog = textflow_models::catalog()
                .iter()
                .filter(|m| m.task == ModelTask::Embedding)
                .collect::<Vec<_>>();
            let default = catalog
                .iter()
                .find(|m| self.model_state(&m.id) == State::Ready)
                .copied()
                .or_else(|| {
                    catalog
                        .iter()
                        .find(|m| m.id == "bge-small-zh-v1.5")
                        .copied()
                })
                .context("请检查模型目录")?;
            let choices = catalog
                .into_iter()
                .map(|m| (m.id.clone(), self.semantic_model_label(m)))
                .collect();
            items.push(
                Item::pick(
                    "model",
                    if existing {
                        "新建时使用"
                    } else {
                        "向量模型"
                    },
                    &default.id,
                    choices,
                )
                .hint("中文可选 BGE Small，多语种可选 E5。标有「内置」或「已就绪」的模型可直接离线使用。"),
            );
            if preset != Preset::Research {
                items.push(Item::pick(
                    "unit",
                    "计算单位",
                    "document",
                    vec![
                        ("document".into(), "文档".into()),
                        ("paragraph".into(), "段落".into()),
                        ("sentence".into(), "句子".into()),
                    ],
                ))
            }
        }
        items.push(backend_field(
            preset,
            existing,
            self.prefs.inference_backend.selected()?,
        ));
        match preset {
            Preset::Phrases => {
                let def = self
                    .ws
                    .definition("semantic_keywords")
                    .context("缺少语义关键词节点")?;
                items.extend(
                    def.params
                        .iter()
                        .map(|p| commands::schema_field(p, &Value::Null, def)),
                );
            }
            Preset::Search => {
                items.push(
                    Item::line("query", "想找什么内容", "")
                        .multi(66.)
                        .required()
                        .hint("例如，哪些研究讨论了储能电池的回收？可每行写一个问题。每个问题生成独立节点，运行后可并排查看前十名。"),
                );
                items.push(
                    Item::flag("hybrid", "融合 BM25 词项排序", true).hint(
                        "按语义和词项名次加权，可在下方调整。BM25 无命中时回退到余弦相似度。",
                    ),
                );
                items.push(
                    Item::flag(
                        "rerank",
                        "使用跨编码器重排候选",
                        self.model_state("mmarco-reranker") == State::Ready,
                    )
                    .hint("需要 mMARCO 重排模型。"),
                );
            }
            Preset::Read => items.push(Item::note(
                "所需模型",
                self.semantic_model_list(&["chinese-sentiment-bert".into(), "chinese-ner".into()]),
            )),
            Preset::Classify | Preset::Stance => {
                items.push(if preset == Preset::Classify {
                    Item::line("labels", "候选类别", "科技，教育，经济，环境")
                        .required()
                        .hint("用逗号分隔 2 至 32 个类别。")
                } else {
                    Item::line("claim", "目标观点", "")
                        .required()
                        .hint("请填写陈述句，例如，城市应优先发展公共交通。")
                });
                items.push(Item::note(
                    "所需模型",
                    self.semantic_model_list(&["minilm-xnli".into()]),
                ));
            }
            Preset::Research => {
                items.push(
                    commands::project_fields::corpus_field(
                        &self.ws,
                        "kind_field",
                        "论文或专利的类型字段",
                        "source",
                    )
                    .required(),
                );
                items.push(Item::line("kind_aliases","文献类型映射（可选）","").multi(84.).hint("每行写 原值=论文、原值=专利 或 原值=其他。留空沿用内置名称。请先确认字段的实际含义。"));
                items.push(
                    commands::project_fields::corpus_field(
                        &self.ws,
                        "research_group_field",
                        "沿用的分组字段（可选）",
                        "",
                    )
                    .hint("不选时独立拟合。选定后仅沿用正整数，缺失或无效的不分组。"),
                );
                items.push(
                    commands::project_fields::corpus_field(
                        &self.ws,
                        "discipline_field",
                        "学科或分类字段",
                        "discipline",
                    )
                    .required()
                    .hint("按文档分析。缺少机构、年份或文献类型会影响相应的指标。"),
                );
            }
            _ => {}
        }
        for &(kind, key) in tuning_fields(preset) {
            if key == "entity_types" {
                items.push(commands::project_fields::entity_types(&Value::Null));
                continue;
            }
            let def = self.ws.definition(kind).context("缺少语义节点定义")?;
            let param = def.parameter(key).context("缺少语义节点参数")?;
            let mut item = commands::schema_field(param, &Value::Null, def);
            item.key = tuning_key(kind, key);
            if preset == Preset::Read && key == "input_source" {
                item.label = "情感模型输入".into();
                item.hint =
                    "实体识别始终使用导入正文。去标题仅移除首行与标题完全相同的正文前缀。".into();
            }
            if key == "top_k" && existing {
                item.label = "新建向量时的候选上限".into();
                item.hint = "复用已有向量时按原节点的上限计算。".into();
            }
            items.push(item);
            if key == "input_source" {
                items.extend(input_previews(self.ws.corpus.first()));
            }
        }
        items.push(Item::flag(
            "csv",
            "另存这组结果为 CSV",
            preset == Preset::Vectors,
        ));
        if preset.vectors() {
            items.push(
                Item::flag("incremental", "复用未变化的向量", true)
                    .hint("同一工作会话开启增量运行，完整重算可在工作流设置中选择。"),
            );
        } else {
            items.push(Item::note("如何复核","运行后在结果表选中一行，按 Ctrl+E 核对原文和分窗。用「试阈值」可基于已存分数预览待确认数量，无需重新推理。"));
        }
        self.show(
            Form::new(format!("{title} · 设置"), items).with_role(forms::FormRole::SemanticSettings)
                .show_fields_when(move |fields, key| template_field_active(fields, key, &reusable))
                .detail(if draft.native_profile() {
                    "将自动连接节点。添加后可以修改参数，再保存并运行。"
                } else {
                    "旧流程添加语义节点后会按新版算法计算。建议先在工作流设置中另存为原生副本。"
                })
                .commit("添加到工作流", move |s, mut v, w, cx| {
                    if preset == Preset::Phrases {
                        let def =
                            s.ws.definition("semantic_keywords")
                                .context("缺少语义关键词节点")?;
                        for param in &def.params {
                            let key = &param.param_id;
                            if v.get(key).is_some() {
                                v[key] = def.value(key, &string(&v[key]), &param.default_value)?;
                            }
                        }
                    }
                    let reused = s
                        .graph
                        .draft
                        .node(field(&v, "source"))
                        .is_some_and(|n| n.node_type == "semantic_embedding");
                    for &(kind, key) in tuning_fields(preset) {
                        let id = tuning_key(kind, key);
                        if (kind == "semantic_rerank" && v["rerank"] != true)
                            || (kind == "semantic_embedding" && reused)
                            || (fusion_parameter(key) && v["hybrid"] != true)
                        {
                            v.as_object_mut().context("请检查语义参数")?.remove(&id);
                            continue;
                        }
                        let def = s.ws.definition(kind).context("缺少语义节点定义")?;
                        let param = def.parameter(key).context("缺少语义节点参数")?;
                        v[&id] = if key == "entity_types" {
                            json!(commands::project_fields::parse_entity_types(&v[&id])?)
                        } else {
                            def.value(key, &string(&v[&id]), &param.default_value)?
                        };
                    }
                    if preset == Preset::Search {
                        let mut questions = field(&v, "query").lines().map(str::trim).filter(|s| !s.is_empty());
                        let first = questions.next().context("请填写检索问题，每行一个。")?.to_owned();
                        let more = json!(questions.collect::<Vec<_>>());
                        v["query"] = first.into();
                        v["additional_queries"] = more;
                    }
                    let template = SemanticTemplate {
                        preset,
                        ..serde_json::from_value(v.clone())?
                    };
                    let edit = template.apply(&s.graph.draft, &s.ws)?;
                    let missing = edit
                        .models
                        .into_iter()
                        .filter(|id| s.model_state(id) != State::Ready)
                        .collect::<Vec<_>>();
                    let count = edit.graph.nodes.len() - s.graph.draft.nodes.len();
                    s.graph.start_edit();
                    s.graph.draft = edit.graph;
                    s.graph.draft.meta.insert("source".into(), json!("manual"));
                    if preset.vectors() {
                        s.graph.incremental = v["incremental"] == true;
                    }
                    s.graph.traced_from = None;
                    s.graph.refresh_projection();
                    if let Some(g)=s.graph.groups.group(&edit.focus).cloned(){
                        s.graph.focus_group(&g);
                    } else {
                        s.graph.center(&edit.focus);
                    }
                    s.graph.tree.scroll_to_bottom();
                    s.notice
                        .done(format!("已连接 {count} 个节点，保存后可运行"));
                    if !missing.is_empty() {
                        s.show(
                            Form::new(
                                "运行前需要安装模型",
                                vec![Item::note("待准备", s.semantic_model_list(&missing))],
                            )
                            .detail("节点已添加到草稿。请在模型中心按提示恢复或安装，打开页面不会自动下载。")
                            .commit(
                                "打开模型中心",
                                |s, _, w, cx| {
                                    s.open_models(w, cx);
                                    Ok(())
                                },
                            ),
                            w,
                            cx,
                        )
                    }
                    Ok(())
                }),
            w,
            cx,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Backend, Item, Preset, backend_field, input_previews, template_field_active};
    use serde_json::json;

    #[test]
    fn classification_preview_follows_the_selected_input() {
        let mut fields = vec![Item::line("input_source", "模型输入", "original")];
        fields.extend(input_previews(Some(
            &json!({"doc_id":"E","title":"案例 E","raw_text":"案例 E\n\n我反对。"}),
        )));
        assert!(template_field_active(
            &fields,
            "input_preview_original",
            &[]
        ));
        assert!(fields[1].value.contains("案例 E\n\n我反对。"));
        fields[0].value = "body".into();
        assert!(template_field_active(&fields, "input_preview_body", &[]));
        assert!(!template_field_active(
            &fields,
            "input_preview_original",
            &[]
        ));
        assert!(fields[2].value.ends_with("\n我反对。"));
        assert!(fields[3].value.ends_with("\n案例 E"));
    }

    #[test]
    fn fusion_parameters_only_appear_for_hybrid_retrieval() {
        let mut fields = [Item::flag("hybrid", "融合", true)];
        for enabled in [true, false] {
            fields[0].value = enabled.to_string();
            for (_, key) in super::tuning_fields(Preset::Search) {
                if super::fusion_parameter(key) {
                    assert_eq!(template_field_active(&fields, key, &[]), enabled, "{key}");
                }
            }
            assert!(template_field_active(&fields, "search_min_similarity", &[]));
        }
    }

    #[test]
    fn new_semantic_plans_use_the_preference_unless_the_preset_excludes_it() {
        for engine in Backend::ALL {
            let map = backend_field(Preset::Map, false, engine);
            assert_eq!(map.value, engine.name());
            let read = backend_field(Preset::Read, false, engine);
            if engine == Backend::SpecializedQ8 {
                assert_eq!(read.value, "rten");
                assert!(read.hint.contains("Q8") && read.hint.contains("RTen CPU"));
            } else {
                assert_eq!(read.value, engine.name());
            }
        }
    }

    #[test]
    fn reusing_vectors_omits_the_new_engine_and_manual_choices_survive() {
        let mut fields = [
            Item::line("source", "接入位置", "existing"),
            backend_field(Preset::Search, true, Backend::RtenParallel),
        ];
        let existing = ["existing".to_owned()];
        assert!(!template_field_active(&fields, "backend", &existing));
        fields[0].value = "fresh".to_owned();
        assert!(template_field_active(&fields, "backend", &existing));
        assert_eq!(fields[1].value, "rten_parallel");
        fields[1].value = "rten".to_owned();
        fields[0].value = "existing".to_owned();
        assert!(!template_field_active(&fields, "backend", &existing));
        fields[0].value = "fresh".to_owned();
        assert!(template_field_active(&fields, "backend", &existing));
        assert_eq!(fields[1].value, "rten");
    }
}
