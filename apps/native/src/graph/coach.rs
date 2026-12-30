//! The example lessons inspect the live draft for nodes, links and values.
//! Personal and sample lessons both follow edits in the ordinary editor.
pub(crate) mod practice;

use super::{Graph, Node, Studio, Workflow, Workspace, arrange, clip};
use anyhow::{Context, Result, ensure};
use textflow_core::semantic::Backend;
use textflow_core::workflow::CatalogEntry;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Sources,
    Prepare,
    Analyze,
    Wire,
    Arrange,
    Tune,
}

const SOURCES: &[&str] = &["corpus_input", "dictionary_input"];
const PREPARE: &[&str] = &[
    "clean_text",
    "normalize_text",
    "tokenize",
    "apply_dictionary_rules",
    "filter_terms",
];

struct Course {
    analysis: &'static [&'static str],
    names: &'static str,
    tune: &'static str,
    parameter: &'static str,
    node_label: &'static str,
    param_label: &'static str,
    trial: u64,
}

const COURSES: [Course; 3] = [
    Course {
        analysis: &["frequency_statistics", "save_csv"],
        names: "词频统计",
        tune: "filter_terms",
        parameter: "min_term_frequency",
        node_label: "过滤词项",
        param_label: "最小词频",
        trial: 3,
    },
    Course {
        analysis: &["cooccurrence_analysis", "save_csv"],
        names: "共现分析",
        tune: "cooccurrence_analysis",
        parameter: "cooccurrence_window",
        node_label: "共现分析",
        param_label: "共现窗口",
        trial: 2,
    },
    Course {
        analysis: &[
            "keyword_extraction",
            "institution_keyword_analysis",
            "save_csv",
        ],
        names: "关键词提取 → 机构关键词分析",
        tune: "keyword_extraction",
        parameter: "top_k_per_doc",
        node_label: "关键词提取",
        param_label: "每文档关键词数",
        trial: 3,
    },
];

impl Step {
    pub(crate) fn how(self, course: usize) -> String {
        let Some(c) = COURSES.get(course) else {
            return "请先选择练习".into();
        };
        match self {
            Self::Sources => "在工作流点“添加节点”加号，从节点库分别添加“语料输入”和“词表输入”。保留当前项目来源。".into(),
            Self::Prepare => "用加号依次添加基础清洗、统一写法、切词、套用词表、过滤词项。在切词节点保持“使用短语词典”和“保留领域短语”开启。".into(),
            Self::Analyze => format!("用加号依次添加 {} → 保存 CSV。", c.names),
            Self::Wire => format!("从上游输出端口接到下游输入，也可用「从选中节点连线」。语料输入 → 基础清洗 → 统一写法 → 切词 → 套用词表 → 过滤词项 → {} → 保存 CSV。另将词表输入连到套用词表。", c.names),
            Self::Arrange => "点“按依赖整理节点”或在画布按 L。检查两条输入路径是否在“套用词表”汇合。Ctrl+Z 可撤销。".into(),
            Self::Tune => format!("双击“{}”，把“{}”改为 {}，点“应用修改”。保留其余设置。", c.node_label, c.param_label, c.trial),
        }
    }
}

/// Used only while the actual parameter sheet is open. Avoid asking
/// someone to open a node a second time or silently prefilling the trial.
pub(crate) fn tuning_in_editor(
    course: usize,
    kind: &str,
) -> Option<(&'static str, &'static str, String)> {
    let c = COURSES.get(course).filter(|c| c.tune == kind)?;
    let effect = match c.parameter {
        "min_term_frequency" => "词频是这个词在全部文档中出现的总次数。低于门槛的词将被过滤。",
        "cooccurrence_window" => "窗口越窄，两个词要靠得越近才会算作一次共现。",
        "top_k_per_doc" => "这个数决定每篇保留多少个关键词。降低它会去掉排名靠后的词。",
        _ => return None,
    };
    Some((
        c.parameter,
        c.param_label,
        format!(
            "{effect}把「{}」设为 {}，再点「应用修改」。其他参数保持原值。",
            c.param_label, c.trial
        ),
    ))
}

pub(crate) fn tune_target(course: usize) -> (&'static str, &'static str) {
    COURSES
        .get(course)
        .map_or(("", ""), |c| (c.tune, c.parameter))
}

/// A bookmark is bound to one workflow, not whichever copy happens to be
/// active now. A clean draft must not silently overwrite an unrelated save.
pub(crate) fn example_graph(s: &Studio, course: usize, workflow: &str) -> Result<()> {
    let c = COURSES.get(course).context("请选择有效练习")?;
    let p = s.project().context("请先打开练习项目")?;
    let original = original_workflow(&p.workflow_definitions, &p.active_workflow_id, workflow)?;
    c.check_path(original, &s.ws, workflow)?;
    c.check_path(&s.graph.draft, &s.ws, workflow)
}

fn original_workflow<'a>(
    flows: &'a [Workflow],
    active: &str,
    workflow: &str,
) -> Result<&'a Workflow> {
    let mut matching = flows.iter().filter(|f| f.workflow_id == workflow);
    let original = matching.next().context("找不到练习原工作流，请新建练习")?;
    ensure!(
        !workflow.is_empty() && matching.next().is_none() && active == workflow,
        "请切回练习原工作流。精灵不会修改或运行其他副本。"
    );
    Ok(original)
}

pub(super) fn editable(s: &Studio) -> Result<()> {
    ensure!(
        s.busy.is_none() && !s.graph.saving && s.graph.drag.is_none(),
        "请等当前任务完成或结束拖动后再修改工作流"
    );
    Ok(())
}

// Shared by the ordinary node picker and the personal builder. Resolve every
// definition before starting a single undo entry for the whole gesture.
fn insert(graph: &mut Graph, ws: &Workspace, defs: &[&CatalogEntry]) -> String {
    graph.start_edit();
    // A guided edit can run before the first paint of a newly opened canvas.
    if graph.camera.z <= 0. {
        graph.camera.z = 1.;
    }
    let mut id = String::new();
    for def in defs {
        let pos = graph.new_location(super::card_height(def.inputs.len(), def.outputs.len()));
        id = graph.draft.add_for_corpus(def, pos, &ws.corpus);
    }
    graph.space_rows();
    graph.center(&id);
    graph.tree.scroll_to_bottom();
    id
}

fn new_node_backend(def: &CatalogEntry, preferred: Backend) -> Option<Backend> {
    if def.runtime["executor"] != "rust.semantic" {
        return None;
    }
    let param = def.parameter("backend")?;
    [preferred, Backend::Rten].into_iter().find(|engine| {
        param
            .options
            .iter()
            .any(|option| option["value"] == engine.name())
    })
}

pub(crate) fn add(s: &mut Studio, kind: &str) -> Result<String> {
    editable(s)?;
    let def = s.ws.definition(kind).context("节点定义不可用")?;
    let id = insert(&mut s.graph, &s.ws, &[def]);
    // Only this entry point creates a fresh node without an explicit config.
    // Copies, saved graphs and templates retain their own engine choices.
    let preferred = s.prefs.inference_backend;
    if let Some(engine) = new_node_backend(def, preferred) {
        let node = s.graph.draft.node_mut(&id).expect("just inserted");
        node.config["backend"] = engine.name().into();
        if engine != preferred {
            s.notice
                .attention("此节点不支持所选默认引擎，已使用 RTen CPU。");
        }
    }
    Ok(id)
}

type Link<'a> = (&'a str, &'a str, &'a str, &'a str);

fn ports<'a>(a: &'a Node, b: &'a Node, ws: &Workspace) -> Result<Link<'a>> {
    let mut pairs = a.outputs.iter().flat_map(|out| {
        b.inputs.iter().filter_map(move |input| {
            ws.port_compatibility
                .can_link(out, input)
                .then_some((out, input))
        })
    });
    let Some((out, input)) = pairs.next().filter(|_| pairs.next().is_none()) else {
        anyhow::bail!(
            "「{}」和「{}」没有唯一的兼容端口，请检查节点",
            a.label,
            b.label
        );
    };
    Ok((&a.node_id, &out.port_id, &b.node_id, &input.port_id))
}

fn edge_link(edge: &textflow_core::workflow::Edge) -> Link<'_> {
    (
        &edge.from_node,
        &edge.from_port,
        &edge.to_node,
        &edge.to_port,
    )
}

#[cfg(test)]
fn linked(graph: &Workflow, ws: &Workspace, links: &[Link<'_>]) -> Result<Workflow> {
    let mut candidate = graph.clone();
    for &(from, out, to, input) in links {
        candidate
            .connect(from, out, to, input, &ws.port_compatibility)
            .with_context(|| {
                let label = |id| graph.node(id).map_or("未知节点", |node| &node.label);
                format!("无法连接「{}」和「{}」", label(from), label(to))
            })?;
    }
    Ok(candidate)
}

#[cfg(test)]
fn install_links(graph: &mut Graph, candidate: Workflow) {
    graph.start_edit();
    graph.draft.edges = candidate.edges;
    let selected = graph
        .draft
        .edges
        .last()
        .expect("added edge")
        .to_node
        .clone();
    graph.center(&selected);
}

fn unique<'a>(flow: &'a Workflow, kind: &str) -> Result<Option<&'a Node>> {
    let mut matching = flow.nodes.iter().filter(|n| n.node_type == kind);
    let Some(node) = matching.next() else {
        return Ok(None);
    };
    ensure!(
        matching.next().is_none(),
        "有多个与「{}」同类型的节点，请核对各自的输入和输出，确认要使用的分支。",
        node.label
    );
    ensure!(
        !node.bypassed(),
        "请双击「{}」并打开“执行此节点”",
        node.label
    );
    match kind {
        "corpus_input" => ensure!(
            node.config["resource_mode"] == "project_corpus"
                && node.config["mode"] == "all_documents",
            "请将「{}」设为当前项目的全部文档",
            node.label
        ),
        "dictionary_input" => ensure!(
            node.config["resource_mode"] == "project_dictionary"
                && node.config["use_phrase_lexicon"] == true,
            "请将「{}」设为当前项目词表，并启用“使用短语词典”",
            node.label
        ),
        "tokenize" => ensure!(
            node.config["use_phrase_lexicon"] == true
                && node.config["preserve_domain_phrases"] == true
                && node.config["tokenizer_backend"] != "character",
            "请在「{}」启用“使用短语词典”和“保留领域短语”，并关闭逐字切分",
            node.label
        ),
        "save_csv" => ensure!(
            node.config["export_csv"] == true,
            "请在「{}」启用 CSV 导出",
            node.label
        ),
        _ => {}
    }
    Ok(Some(node))
}

impl Course {
    fn group(&self, step: Step) -> &'static [&'static str] {
        match step {
            Step::Sources => SOURCES,
            Step::Prepare => PREPARE,
            Step::Analyze => self.analysis,
            _ => &[],
        }
    }

    fn pairs(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        let main =
            std::iter::once("corpus_input").chain(PREPARE.iter().chain(self.analysis).copied());
        main.clone().zip(main.skip(1)).chain(std::iter::once((
            "dictionary_input",
            "apply_dictionary_rules",
        )))
    }

    // Validate the subset already present, including manually connected
    // edges. Missing nodes and links are expected on the early steps.
    fn check_path(&self, flow: &Workflow, ws: &Workspace, workflow: &str) -> Result<()> {
        ensure!(
            !workflow.is_empty() && flow.workflow_id == workflow && flow.native_profile(),
            "请切回练习原工作流。精灵不会修改或运行其他副本。"
        );
        for (i, node) in flow.nodes.iter().enumerate() {
            let kind = node.node_type.as_str();
            ensure!(
                SOURCES.contains(&kind) || PREPARE.contains(&kind) || self.analysis.contains(&kind),
                "「{}」不在本课流程中。请保留自己的修改，另建练习或使用 F2 查找单项操作。",
                node.label
            );
            ensure!(
                !node.node_id.is_empty()
                    && flow.nodes[..i].iter().all(
                        |prev| prev.node_id != node.node_id && prev.node_type != node.node_type
                    ),
                "「{}」的类型或编号重复。请手动检查工作流分支。",
                node.label
            );
            let def = ws.definition(kind).context("缺少课程节点定义")?;
            ensure!(
                node.inputs == def.inputs && node.outputs == def.outputs,
                "「{}」的端口和本课不一致，请检查节点。",
                node.label
            );
        }
        for (i, edge) in flow.edges.iter().enumerate() {
            let (a, b) = flow
                .node(&edge.from_node)
                .zip(flow.node(&edge.to_node))
                .context("连线端点缺失，请先检查画布。")?;
            ensure!(
                self.pairs()
                    .any(|(from, to)| a.node_type == from && b.node_type == to)
                    && flow.edges[..i]
                        .iter()
                        .all(|other| other.from_node != edge.from_node
                            && other.edge_id != edge.edge_id)
                    && edge_link(edge) == ports(a, b, ws)?,
                "「{}」到「{}」有额外连线或端口不符。请先核对分支，精灵会保留现有修改。",
                a.label,
                b.label
            );
        }
        Ok(())
    }

    fn missing<'a>(&self, flow: &'a Workflow, ws: &Workspace) -> Result<Vec<Link<'a>>> {
        let mut links = vec![];
        for (from, to) in self.pairs() {
            let a = unique(flow, from)?.context("请先添加练习需要的上游节点")?;
            let b = unique(flow, to)?.context("请先添加练习需要的下游节点")?;
            let link = ports(a, b, ws)?;
            if !flow.edges.iter().any(|e| edge_link(e) == link) {
                links.push(link);
            }
        }
        Ok(links)
    }

    fn complete(&self, flow: &Workflow, ws: &Workspace, step: Step) -> Result<bool> {
        for group in [Step::Sources, Step::Prepare, Step::Analyze] {
            for &kind in self.group(group) {
                if unique(flow, kind)?.is_none() {
                    return Ok(false);
                }
            }
            if group == step {
                return Ok(true);
            }
        }
        if !self.missing(flow, ws)?.is_empty() {
            return Ok(false);
        }
        match step {
            Step::Arrange => Ok(flow
                .nodes
                .iter()
                .zip(arrange::place(flow)?)
                .all(|(n, p)| n.position == p)),
            Step::Tune => Ok(
                unique(flow, self.tune)?.is_some_and(|n| n.config[self.parameter] == self.trial)
            ),
            _ => Ok(true),
        }
    }

    fn hint(
        &self,
        flow: &Workflow,
        ws: &Workspace,
        step: Step,
        sheet: Option<&str>,
    ) -> Result<Option<String>> {
        for group in [Step::Sources, Step::Prepare, Step::Analyze] {
            let mut missing = vec![];
            for &kind in self.group(group) {
                if unique(flow, kind)?.is_none() {
                    missing.push(ws.definition(kind).context("找不到对应的节点定义")?);
                }
            }
            if let Some(next) = missing.first() {
                let title = super::catalog::entry(&next.kind)
                    .map_or(next.title.as_str(), |entry| entry.title);
                if sheet.is_some() {
                    return Ok(Some(format!(
                        "搜索「{title}」，选中后点「添加到画布」。自定义名称可留空，画布上默认显示「{}」。",
                        next.title
                    )));
                }
                return Ok(Some(format!(
                    "本步还需 {} 个节点。点「添加节点」，搜索「{title}」，选中后点「添加到画布」。默认名称是「{}」。",
                    missing.len(),
                    next.title
                )));
            }
            if group == step {
                return Ok(None);
            }
        }
        let links = self.missing(flow, ws)?;
        // Starting with another valid source is fine. While the ordinary
        // connection dialog is open, describe its own available destination.
        let next = sheet
            .and_then(|start| links.iter().find(|link| link.0 == start))
            .or_else(|| links.first());
        if let Some(&(from, out, to, input)) = next {
            let a = flow.node(from).context("请检查连线起点")?;
            let b = flow.node(to).context("请检查连线终点")?;
            let output = a
                .outputs
                .iter()
                .find(|p| p.port_id == out)
                .context("请检查输出端口")?;
            let dest = b
                .inputs
                .iter()
                .find(|p| p.port_id == input)
                .context("请检查输入端口")?;
            if dest.extra.get("allow_multiple").is_none_or(|v| v != true)
                && flow
                    .edges
                    .iter()
                    .any(|e| e.to_node == to && e.to_port == input)
            {
                return Ok(Some(format!(
                    "还差 {} 条连线。“{}”的“{}”已占用，请先用“查看和断开连接”核对原连线。",
                    links.len(),
                    clip(&b.label, 10),
                    dest.label
                )));
            }
            if let Some(start) = sheet {
                return Ok(Some(if start == from {
                    format!(
                        "在「输出 → 下游输入」选择「{} → {} · {}」，再点「连接」。",
                        output.label,
                        clip(&b.label, 10),
                        dest.label
                    )
                } else {
                    format!(
                        "这次要从「{}」接到「{}」。当前起点不同，按 Esc 返回，选好起点再点连线。",
                        clip(&a.label, 10),
                        clip(&b.label, 10)
                    )
                }));
            }
            return Ok(Some(format!(
                "还差 {} 条连线。选「{}」，点「从选中节点连线」，选「{} → {} · {}」，点「连接」。也可以直接连接这两个端口。",
                links.len(),
                clip(&a.label, 10),
                output.label,
                clip(&b.label, 10),
                dest.label
            )));
        }
        if self.complete(flow, ws, step)? {
            return Ok(None);
        }
        match step {
            Step::Arrange => Ok(Some(
                "在画布按 L 或点“按依赖整理节点”，检查两条输入是否在“套用词表”汇合。".into(),
            )),
            Step::Tune => {
                let node = unique(flow, self.tune)?.context("请先添加要调整的节点")?;
                Ok(Some(format!(
                    "双击“{}”，把“{}”从 {} 改为 {}，点“应用修改”。",
                    clip(&node.label, 10),
                    self.param_label,
                    node.config[self.parameter],
                    self.trial
                )))
            }
            _ => Ok(None),
        }
    }

    #[cfg(test)]
    fn build(&self, graph: &mut Graph, ws: &Workspace, step: Step) -> Result<()> {
        let flow = &graph.draft;
        if self.complete(flow, ws, step)? {
            return Ok(());
        }
        let previous = match step {
            Step::Sources => None,
            Step::Prepare => Some(Step::Sources),
            Step::Analyze => Some(Step::Prepare),
            Step::Wire => Some(Step::Analyze),
            Step::Arrange | Step::Tune => Some(Step::Wire),
        };
        if let Some(previous) = previous {
            ensure!(
                self.complete(flow, ws, previous)?,
                "请先完成前面的节点和连线步骤"
            );
        }
        match step {
            Step::Sources | Step::Prepare | Step::Analyze => {
                let mut defs = vec![];
                for &kind in self.group(step) {
                    if unique(flow, kind)?.is_none() {
                        defs.push(
                            ws.definition(kind)
                                .with_context(|| format!("缺少节点定义 {kind}"))?,
                        );
                    }
                }
                insert(graph, ws, &defs);
            }
            Step::Wire => {
                let candidate = linked(flow, ws, &self.missing(flow, ws)?)?;
                install_links(graph, candidate);
            }
            Step::Arrange => {
                ensure!(
                    flow.nodes.len() == SOURCES.len() + PREPARE.len() + self.analysis.len(),
                    "流程还有其他节点。若要一起整理，请在画布按 L，可用 Ctrl+Z 撤销。"
                );
                graph.arrange()?;
            }
            Step::Tune => anyhow::bail!("请在节点参数中手动调整设置。"),
        }
        Ok(())
    }
}

pub(crate) fn status(s: &Studio, course: usize, step: Step) -> Result<bool> {
    COURSES
        .get(course)
        .context("请选择有效练习")?
        .complete(&s.graph.draft, &s.ws, step)
}

pub(crate) fn picker_hint(s: &Studio, course: usize, step: Step) -> Option<String> {
    COURSES
        .get(course)?
        .hint(&s.graph.draft, &s.ws, step, Some(&s.graph.selected))
        .unwrap_or_else(|e| Some(clip(&e.to_string(), 60)))
}

pub(crate) fn next_hint(s: &Studio, course: usize, step: Step) -> Option<String> {
    COURSES
        .get(course)?
        .hint(&s.graph.draft, &s.ws, step, None)
        .unwrap_or_else(|e| Some(clip(&e.to_string(), 60)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    impl Course {
        // Produce the same edited draft a user would create in the parameter
        // sheet. No production path writes an example's trial value.
        fn apply(&self, graph: &mut Graph, ws: &Workspace, step: Step) -> Result<()> {
            if step != Step::Tune {
                return self.build(graph, ws, step);
            }
            let flow = &graph.draft;
            if self.complete(flow, ws, step)? {
                return Ok(());
            }
            ensure!(self.complete(flow, ws, Step::Wire)?, "incomplete workflow");
            let node = unique(flow, self.tune)?.context("missing node")?;
            let id = node.node_id.clone();
            let def = ws.definition(self.tune).context("missing definition")?;
            let param = def.parameter(self.parameter).context("missing parameter")?;
            let current = &node.config[self.parameter];
            ensure!(current == &param.default_value, "custom value");
            let value = def.value(self.parameter, &self.trial.to_string(), current)?;
            graph.start_edit();
            graph.draft.node_mut(&id).unwrap().config[self.parameter] = value;
            graph.center(&id);
            Ok(())
        }
    }

    #[test]
    fn new_model_nodes_only_accept_declared_backends() {
        let mut def = CatalogEntry {
            kind: "semantic_embedding".into(),
            runtime: json!({"executor":"rust.semantic"}),
            ..Default::default()
        };
        let selected = Backend::RtenParallel;
        assert_eq!(new_node_backend(&def, selected), None);
        def.params.push(
            serde_json::from_value(json!({
                "param_id":"backend", "label":"推理引擎", "kind":"enum",
                "default_value":"inherit", "options":[{"value":"inherit"}]
            }))
            .unwrap(),
        );
        assert_eq!(new_node_backend(&def, selected), None);
        def.params[0].options.push(json!({"value":"rten"}));
        assert_eq!(new_node_backend(&def, selected), Some(Backend::Rten));
        def.params[0].options.push(json!({"value":"rten_parallel"}));
        assert_eq!(new_node_backend(&def, selected), Some(selected));
        assert_eq!(def.params[0].default_value, "inherit");
        def.runtime = json!({"executor":"wasm"});
        assert_eq!(new_node_backend(&def, selected), None);
    }

    fn workspace() -> Workspace {
        let mut catalog: Value =
            serde_json::from_str(include_str!("../../../../resources/native-catalog.json"))
                .unwrap();
        Workspace {
            node_definitions: serde_json::from_value(catalog["node_definitions"].take()).unwrap(),
            port_compatibility: serde_json::from_value(catalog["port_compatibility"].take())
                .unwrap(),
            ..Default::default()
        }
    }

    fn blank() -> Graph {
        let mut flow = Workflow {
            workflow_id: "practice".into(),
            ..Default::default()
        };
        flow.mark_native().unwrap();
        let mut graph = Graph::default();
        graph.load(Some(&flow), true);
        graph
    }

    #[test]
    fn guided_actions_are_bound_to_the_original_workflow_even_when_a_copy_looks_identical()
    -> Result<()> {
        let ws = workspace();
        let original = blank().draft;
        let check = |flow: &Workflow| COURSES[0].check_path(flow, &ws, "practice");
        check(&original)?;
        let mut copy = original.clone();
        copy.workflow_id = "copy".into();
        assert!(check(&copy).is_err());
        let mut flows = vec![copy, original.clone()];
        assert!(original_workflow(&flows, "copy", "practice").is_err());
        assert!(original_workflow(&flows, "practice", "").is_err());
        assert_eq!(
            original_workflow(&flows, "practice", "practice")?,
            &original
        );
        flows.push(original);
        assert!(original_workflow(&flows, "practice", "practice").is_err());
        Ok(())
    }

    #[test]
    fn guard_accepts_manual_progress_but_rejects_extra_nodes_branches_and_ports() -> Result<()> {
        let ws = workspace();
        for course in &COURSES {
            let mut graph = blank();
            for step in [Step::Sources, Step::Prepare, Step::Analyze, Step::Wire] {
                course.apply(&mut graph, &ws, step)?;
            }
            let mut partial = graph.draft;
            partial.nodes.reverse();
            partial.nodes[0].label = "自己的名称".into();
            partial.edges.remove(0);
            let check = |flow: &Workflow| course.check_path(flow, &ws, "practice");
            check(&partial)?;
            let mut duplicate = partial.clone();
            duplicate.add(ws.definition("tokenize").unwrap(), Default::default());
            assert!(check(&duplicate).is_err());
            let mut extra = partial.clone();
            extra.add(
                ws.definition("term_document_analysis").unwrap(),
                Default::default(),
            );
            assert!(check(&extra).is_err());
            let mut branch = partial.clone();
            branch.edges.push(branch.edges[0].clone());
            branch.edges.last_mut().unwrap().edge_id = "extra".into();
            assert!(check(&branch).is_err());
            let mut wrong = partial.clone();
            wrong.edges[0].to_port = "unknown-port".into();
            assert!(check(&wrong).is_err());
            let mut unknown = partial.clone();
            unknown
                .nodes
                .iter_mut()
                .find(|n| n.node_type == "corpus_input")
                .unwrap()
                .outputs[0]
                .port_id = "unknown-port".into();
            assert!(check(&unknown).is_err());
            // A real, type-compatible shortcut still changes this lesson.
            let from = unique(&partial, "corpus_input")?.unwrap().node_id.clone();
            let to = unique(&partial, "filter_terms")?.unwrap().node_id.clone();
            partial.edges.retain(|edge| edge.to_node != to);
            partial.connect(
                &from,
                "corpus",
                &to,
                "token_corpus_in",
                &ws.port_compatibility,
            )?;
            let before = partial.clone();
            assert!(check(&partial).is_err());
            assert_eq!(before, partial);
        }
        Ok(())
    }

    #[test]
    fn each_lesson_compiles_and_every_step_is_idempotent_and_undoable() -> Result<()> {
        let ws = workspace();
        for (index, course) in COURSES.iter().enumerate() {
            let mut graph = blank();
            let def = ws.definition(course.tune).unwrap();
            let param = def.parameter(course.parameter).unwrap();
            assert_eq!(def.title, course.node_label);
            assert_eq!(param.label, course.param_label);
            assert_eq!(param.default_value, [1, 5, 10][index]);
            for step in [
                Step::Sources,
                Step::Prepare,
                Step::Analyze,
                Step::Wire,
                Step::Arrange,
                Step::Tune,
            ] {
                let prior = graph.draft.clone();
                assert!(!course.complete(&graph.draft, &ws, step)?);
                if step == Step::Tune {
                    assert!(course.build(&mut graph, &ws, step).is_err());
                    assert_eq!(graph.draft, prior);
                }
                course.apply(&mut graph, &ws, step)?;
                assert!(course.complete(&graph.draft, &ws, step)?);
                assert_eq!(
                    COURSES[0].check_path(&graph.draft, &ws, "practice").is_ok(),
                    index == 0 || matches!(step, Step::Sources | Step::Prepare)
                );
                course.check_path(&graph.draft, &ws, "practice")?;
                assert!(graph.dirty);
                let current = graph.draft.clone();
                course.apply(&mut graph, &ws, step)?;
                assert_eq!(graph.draft, current);
                graph.history(false);
                assert_eq!(graph.draft, prior);
                graph.history(true);
                assert_eq!(graph.draft, current);
                if matches!(step, Step::Wire | Step::Tune) {
                    let inspection = textflow_core::inspect_workflow(&current).unwrap();
                    assert_eq!(inspection.outputs, [("保存 CSV".into(), 1)]);
                    assert!(inspection.models.is_empty());
                    assert_eq!(current.nodes.len(), [9, 9, 10][index]);
                    assert_eq!(current.edges.len(), current.nodes.len() - 1);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn tuning_inside_the_editor_explains_the_open_parameter() {
        for (i, c) in COURSES.iter().enumerate() {
            let (key, label, advice) = super::tuning_in_editor(i, c.tune).unwrap();
            assert_eq!(key, c.parameter);
            assert_eq!(label, c.param_label);
            assert!(
                !advice.contains("双击")
                    && advice.contains(&c.trial.to_string())
                    && advice.contains("应用修改")
            );
            assert!(super::tuning_in_editor(i, "corpus_input").is_none());
        }
    }

    #[test]
    fn manual_hints_follow_actual_nodes_ports_values_and_undo() -> Result<()> {
        let ws = workspace();
        let mut graph = blank();
        let course = &COURSES[0];
        let hint = |graph: &Graph, step| {
            course
                .hint(&graph.draft, &ws, step, None)
                .unwrap()
                .unwrap_or_default()
        };
        assert_eq!(tune_target(0), ("filter_terms", "min_term_frequency"));
        assert_eq!(tune_target(10), ("", ""));
        assert!(hint(&graph, Step::Sources).contains("选择项目语料"));
        assert!(hint(&graph, Step::Sources).contains("语料输入"));
        insert(&mut graph, &ws, &[ws.definition("corpus_input").unwrap()]);
        assert!(hint(&graph, Step::Sources).contains("词表输入"));
        for step in [Step::Sources, Step::Prepare, Step::Analyze] {
            course.apply(&mut graph, &ws, step)?;
            assert!(hint(&graph, step).is_empty());
        }
        let text = hint(&graph, Step::Wire);
        assert!(text.contains("8 条") && text.contains("语料 → 基础清洗 · 语料输入"));
        let dictionary = unique(&graph.draft, "dictionary_input")?.unwrap();
        let alternate = course
            .hint(&graph.draft, &ws, Step::Wire, Some(&dictionary.node_id))?
            .unwrap();
        assert!(alternate.contains("套用词表") && !alternate.contains("按 Esc"));
        let next = course.missing(&graph.draft, &ws)?[0];
        let candidate = linked(&graph.draft, &ws, &[next])?;
        install_links(&mut graph, candidate);
        assert!(hint(&graph, Step::Wire).contains("7 条"));
        graph.history(false);
        assert_eq!(hint(&graph, Step::Wire), text);
        course.apply(&mut graph, &ws, Step::Wire)?;
        assert!(hint(&graph, Step::Arrange).contains("按 L"));
        assert!(hint(&graph, Step::Tune).contains("从 1 改为 3"));
        course.apply(&mut graph, &ws, Step::Tune)?;
        assert!(hint(&graph, Step::Tune).is_empty());
        Ok(())
    }

    #[test]
    fn manually_added_nodes_and_wires_are_reused_and_conflicts_are_atomic() -> Result<()> {
        let ws = workspace();
        let mut graph = blank();
        let course = &COURSES[0];
        let source = insert(&mut graph, &ws, &[ws.definition("corpus_input").unwrap()]);
        graph.draft.node_mut(&source).unwrap().label = "自己命名".into();
        for step in [Step::Sources, Step::Prepare, Step::Analyze] {
            course.apply(&mut graph, &ws, step)?;
        }
        let clean = unique(&graph.draft, "clean_text")?.unwrap().node_id.clone();
        graph.draft.connect(
            &source,
            "corpus",
            &clean,
            "corpus_in",
            &ws.port_compatibility,
        )?;
        let manual = graph.draft.edges[0].clone();
        let filter = unique(&graph.draft, "filter_terms")?
            .unwrap()
            .node_id
            .clone();
        graph.draft.connect(
            &source,
            "corpus",
            &filter,
            "token_corpus_in",
            &ws.port_compatibility,
        )?;
        let before = graph.draft.clone();
        let undo = graph.undo.len();
        assert!(course.apply(&mut graph, &ws, Step::Wire).is_err());
        assert_eq!(graph.draft, before);
        assert_eq!(graph.undo.len(), undo);
        graph.draft.edges.pop();
        course.apply(&mut graph, &ws, Step::Wire)?;
        assert_eq!(graph.draft.edges[0], manual);
        assert_eq!(graph.draft.node(&source).unwrap().label, "自己命名");
        graph.draft.node_mut(&filter).unwrap().config["min_term_frequency"] = json!(7);
        let prior = graph.draft.clone();
        assert!(course.apply(&mut graph, &ws, Step::Tune).is_err());
        assert_eq!(graph.draft, prior);
        graph.draft.node_mut(&filter).unwrap().config["min_term_frequency"] = json!(3);
        assert!(course.complete(&graph.draft, &ws, Step::Tune)?);
        Ok(())
    }

    #[test]
    fn existing_settings_and_extra_branches_are_not_replaced() -> Result<()> {
        let ws = workspace();
        let mut graph = blank();
        let course = &COURSES[2];
        for step in [Step::Sources, Step::Prepare, Step::Analyze, Step::Wire] {
            course.apply(&mut graph, &ws, step)?;
        }
        insert(
            &mut graph,
            &ws,
            &[ws.definition("term_document_analysis").unwrap()],
        );
        let prior = graph.draft.clone();
        assert!(course.apply(&mut graph, &ws, Step::Arrange).is_err());
        assert_eq!(graph.draft, prior);
        graph.arrange()?;
        assert!(course.complete(&graph.draft, &ws, Step::Arrange)?);
        let id = unique(&graph.draft, "tokenize")?.unwrap().node_id.clone();
        graph.draft.node_mut(&id).unwrap().config["use_phrase_lexicon"] = json!(false);
        assert!(course.complete(&graph.draft, &ws, Step::Prepare).is_err());
        graph.draft.node_mut(&id).unwrap().config["use_phrase_lexicon"] = json!(true);
        insert(
            &mut graph,
            &ws,
            &[ws.definition("keyword_extraction").unwrap()],
        );
        let prior = graph.draft.clone();
        assert!(course.apply(&mut graph, &ws, Step::Tune).is_err());
        assert_eq!(graph.draft, prior);
        Ok(())
    }
}
