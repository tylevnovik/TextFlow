//! Guided graph edits. The workspace owns the catalog and the compiler
//! validates the complete draft before it enters the undo stack.
use super::*;
use anyhow::{Context as _, Result};
use textflow_models::{State, Task as ModelTask};
use workflow::{Preset, SemanticTemplate};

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
            "找出代表文章含义的词组",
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
        ("models", "模型中心", "下载、离线导入和检查模型", Icon::Box),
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
    pub fn semantic_model_list(&self, ids: &[String]) -> String {
        ids.iter()
            .filter_map(|id| textflow_models::model(id).ok())
            .map(|m| {
                let state = match self.model_state(&m.id) {
                    State::Ready => "已就绪",
                    State::Corrupt => "需修复",
                    State::Missing => "未安装",
                };
                format!("{}  ·  {state}", m.name)
            })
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
        let existing = nodes.iter().any(|n| n.node_type == "semantic_embedding");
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
            .hint(if existing {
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
                .map(|m| {
                    let state = match self.model_state(&m.id) {
                        State::Ready => "已就绪".to_owned(),
                        State::Corrupt => "需修复".into(),
                        State::Missing => format!("{:.0} MB", m.bytes() as f64 / 1e6),
                    };
                    (m.id.clone(), format!("{} · {state}", m.name))
                })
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
                .hint("中文可选 BGE Small，多语种可选 E5。模型需在模型中心单独安装。"),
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
            items.push(
                Item::pick(
                    "backend",
                    "推理引擎",
                    "rten",
                    vec![
                        ("rten".into(), "RTen · Rust CPU".into()),
                        ("ort".into(), "ONNX Runtime · CPU".into()),
                        ("directml".into(), "DirectML · Windows GPU".into()),
                    ],
                )
                .hint("RTen 随程序提供。其他引擎需要另装加速包。"),
            );
        }
        match preset {
            Preset::Search => {
                items.push(
                    Item::line("query", "想找什么内容", "")
                        .required()
                        .hint("例如，哪些研究讨论了储能电池的回收？"),
                );
                items.push(Item::flag("hybrid", "融合 BM25 词项排序", true));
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
                items.push(Item::line("kind_field", "论文或专利的类型字段", "source").required());
                items.push(
                    Item::line("discipline_field", "学科或分类字段", "discipline")
                        .required()
                        .hint("按文档分析。缺少机构、年份或文献类型会影响相应的指标。"),
                );
            }
            _ => {}
        }
        items.push(Item::flag(
            "csv",
            "另存这组结果为 CSV",
            preset == Preset::Vectors,
        ));
        items.push(
            Item::flag("incremental", "复用未变化的向量", true)
                .hint("同一工作会话开启增量运行，完整重算可在工作流设置中选择。"),
        );
        self.show(
            Form::new(format!("{title} · 设置"), items)
                .detail(if draft.native_profile() {
                    "将自动连接节点。添加后可以修改参数，再保存并运行。"
                } else {
                    "旧流程添加语义节点后会按新版算法计算。建议先在工作流设置中另存为原生副本。"
                })
                .commit("添加到工作流", move |s, v, w, cx| {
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
                    s.graph.incremental = v["incremental"] == true;
                    s.graph.traced_from = None;
                    s.graph.axis = Axis::from_columns(
                        s.graph.draft.nodes.iter().map(|n| n.position.x).collect(),
                    );
                    s.graph.center(&edit.focus);
                    s.graph.tree.scroll_to_bottom();
                    s.notice
                        .done(format!("已连接 {count} 个节点，保存后可运行"));
                    if !missing.is_empty() {
                        s.show(
                            Form::new(
                                "运行前需要安装模型",
                                vec![Item::note("待准备", s.semantic_model_list(&missing))],
                            )
                            .detail("节点已添加到草稿。可以稍后安装，打开模型中心不会自动下载。")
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
