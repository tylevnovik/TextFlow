//! Atomic semantic workflow edits. A template is saved as normal, editable
//! nodes and edges. Executing a saved project never depends on template data.
use super::{Node, Position, Workflow};
use crate::model::Workspace;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Map,
    Search,
    Compare,
    Phrases,
    Research,
    Read,
    Classify,
    Stance,
    Vectors,
}
impl Preset {
    pub fn vectors(self) -> bool {
        !matches!(self, Self::Read | Self::Classify | Self::Stance)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct SemanticTemplate {
    pub source: String,
    pub model: String,
    pub backend: String,
    pub unit: String,
    pub preset: Preset,
    pub query: String,
    pub labels: String,
    pub claim: String,
    pub kind_field: String,
    pub discipline_field: String,
    pub rerank: bool,
    pub hybrid: bool,
    pub export_vectors: bool,
    pub csv: bool,
}
impl Default for SemanticTemplate {
    fn default() -> Self {
        Self {
            source: String::new(),
            model: crate::semantic::Embedding::default().model,
            backend: "rten".into(),
            unit: "document".into(),
            preset: Preset::Map,
            query: String::new(),
            labels: String::new(),
            claim: String::new(),
            kind_field: "source".into(),
            discipline_field: "discipline".into(),
            rerank: false,
            hybrid: true,
            export_vectors: false,
            csv: false,
        }
    }
}

pub struct SemanticEdit {
    pub graph: Workflow,
    pub focus: String,
    pub models: Vec<String>,
}

impl Workflow {
    /// Offer only live paths that the native compiler can lower. For a corpus
    /// with no token processing yet the template can add the missing tokenizer.
    pub fn semantic_inputs(&self, preset: Preset) -> Vec<&Node> {
        let mut sources = Vec::new();
        for kind in [
            "semantic_embedding",
            "filter_terms",
            "apply_dictionary_rules",
            "tokenize",
            "normalize_text",
            "clean_text",
            "filter_by_metadata",
            "sample_corpus",
            "deduplicate_documents",
            "normalize_metadata",
            "corpus_input",
        ] {
            if kind == "semantic_embedding" && (!preset.vectors() || preset == Preset::Vectors) {
                continue;
            }
            if kind == "normalize_text" && !sources.is_empty() {
                break;
            }
            let before = sources.len();
            sources.extend(self.nodes.iter().filter(|n| {
                n.node_type == kind
                    && !n.bypassed()
                    && !(kind == "semantic_embedding"
                        && preset == Preset::Research
                        && n.config.get("unit").is_some_and(|v| v != "document"))
            }));
            if !matches!(
                kind,
                "semantic_embedding" | "filter_terms" | "apply_dictionary_rules" | "tokenize"
            ) && sources.len() > before
            {
                break;
            }
        }
        sources
    }
}

fn append(
    g: &mut Workflow,
    ws: &Workspace,
    kind: &str,
    source: &str,
    config: Value,
) -> Result<String> {
    let def = ws
        .definition(kind)
        .with_context(|| format!("缺少 {kind} 节点定义"))?;
    let input = def.inputs.first().context("此节点需要一个输入")?;
    let src = g.node(source).context("找不到上游节点")?;
    let out = src
        .outputs
        .iter()
        .find(|p| ws.port_compatibility.can_link(p, input))
        .context("此来源没有可用的输出端口")?
        .port_id
        .clone();
    let mut pos = Position {
        x: src.position.x + 450.,
        y: src.position.y,
    };
    // Do not rearrange existing manually placed nodes.
    let mut occupied = g
        .nodes
        .iter()
        .filter(|n| (n.position.x - pos.x).abs() < 355.)
        .map(|n| n.position.y)
        .collect::<Vec<_>>();
    occupied.sort_by(f32::total_cmp);
    for y in occupied {
        if (y - pos.y).abs() < 250. {
            pos.y = y + 295.;
        }
    }
    let label = (1..)
        .map(|i| {
            if i == 1 {
                def.title.clone()
            } else {
                format!("{} · {i}", def.title)
            }
        })
        .find(|s| g.nodes.iter().all(|n| &n.label != s))
        .unwrap();
    let id = g.add(def, pos);
    let node = g.node_mut(&id).unwrap();
    node.label = label;
    for (key, value) in config.as_object().context("节点参数格式有误")? {
        ensure!(def.parameter(key).is_some(), "无法设置 {key}");
        node.config[key] = value.clone();
    }
    g.connect(source, &out, &id, &input.port_id, &ws.port_compatibility)?;
    Ok(id)
}

impl SemanticTemplate {
    pub fn apply(&self, original: &Workflow, ws: &Workspace) -> Result<SemanticEdit> {
        let mut graph = original.clone();
        graph.mark_native()?;
        let source = graph
            .semantic_inputs(self.preset)
            .into_iter()
            .find(|n| n.node_id == self.source)
            .context("请指定可用的语料或文本向量节点")?;
        let mut parent = source.node_id.clone();
        let is_embedding = source.node_type == "semantic_embedding";
        if !is_embedding
            && !matches!(
                source.node_type.as_str(),
                "filter_terms" | "apply_dictionary_rules" | "tokenize"
            )
        {
            parent = append(&mut graph, ws, "tokenize", &parent, json!({}))?;
        }
        let mut added = Vec::new();
        if self.preset.vectors() && !is_embedding {
            let params = json!({"model":self.model,"unit":self.unit,"backend":self.backend,
                "export_vectors":self.export_vectors||self.preset==Preset::Vectors});
            parent = append(&mut graph, ws, "semantic_embedding", &parent, params)?;
            added.push(parent.clone());
        }
        use Preset::*;
        let steps = match self.preset {
            Map => vec![
                ("semantic_clusters", json!({})),
                ("semantic_topics", json!({})),
                ("semantic_projection", json!({})),
            ],
            Search => vec![(
                "semantic_search",
                json!({"query":self.query.trim(),"hybrid":self.hybrid}),
            )],
            Compare => vec![
                ("semantic_neighbors", json!({})),
                ("semantic_duplicates", json!({})),
            ],
            Phrases => vec![("semantic_keywords", json!({}))],
            Research => vec![(
                "semantic_research",
                json!({"kind_field":self.kind_field.trim(),"discipline_field":self.discipline_field.trim()}),
            )],
            Read => vec![
                ("semantic_sentiment", json!({})),
                ("semantic_ner", json!({})),
            ],
            Classify => vec![("semantic_zero_shot", json!({"labels":self.labels.trim()}))],
            Stance => vec![("semantic_stance", json!({"claim":self.claim.trim()}))],
            Vectors => vec![],
        };
        for (kind, config) in steps {
            added.push(append(&mut graph, ws, kind, &parent, config)?);
        }
        if self.preset == Search && self.rerank {
            added.push(append(
                &mut graph,
                ws,
                "semantic_rerank",
                added.last().unwrap(),
                json!({}),
            )?);
        }
        if self.csv {
            // Place the output beyond the deepest analysis in this branch,
            // so edges never loop backwards through another card.
            let anchor = added.last().unwrap();
            let sink = append(&mut graph, ws, "save_csv", anchor, json!({}))?;
            for id in &added {
                let outputs = graph.node(id).unwrap().outputs.clone();
                for output in outputs.iter().skip(usize::from(id == anchor)) {
                    graph.connect(
                        id,
                        &output.port_id,
                        &sink,
                        "table_in",
                        &ws.port_compatibility,
                    )?;
                }
            }
        }
        let inspection = crate::inspect_workflow(&graph)
            .map_err(|issue| anyhow::anyhow!("{}", issue.message))?;
        Ok(SemanticEdit {
            graph,
            focus: added.pop().unwrap(),
            models: inspection.models,
        })
    }
}
