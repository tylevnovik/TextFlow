//! Coverage snapshot of the actual editor. The opt-in refresh writes only
//! the four inventories and index under docs/node-audit/current.
use super::{ENTRIES, GROUPS};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    path::Path,
};
use textflow_core::{
    engine::{Action, Config, Session},
    model::{Corpus, Workspace, string},
    workflow::{
        CatalogEntry, ConnectionRoute, Node, ParameterState, Position, Workflow, parameter_state,
        parameter_tier,
    },
};

type Csv = csv::Writer<Vec<u8>>;
fn sheet<const N: usize>(labels: [&str; N]) -> Result<Csv> {
    let mut w = csv::Writer::from_writer(Vec::new());
    w.write_record(labels)?;
    Ok(w)
}
fn save(path: &Path, expected: Vec<u8>) -> Result<()> {
    if std::env::var("TEXTFLOW_REFRESH_NODE_AUDIT").as_deref() == Ok("1") {
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, &expected)?;
    }
    let actual = fs::read_to_string(path).with_context(|| path.display().to_string())?;
    ensure!(
        actual.replace("\r\n", "\n").as_bytes() == expected,
        "{} 已与工作台不同。请检查节点变化，按清单说明重新生成。",
        path.display()
    );
    Ok(())
}

fn mode(n: &Node) -> Vec<(&'static str, Node)> {
    let mut variants = vec![("默认", n.clone())];
    let mut extra = |name, key: &str, value: &str| {
        let mut changed = n.clone();
        changed.config[key] = json!(value);
        variants.push((name, changed));
    };
    match n.node_type.as_str() {
        "conditional_router" => extra("表格", "source_kind", "table_field"),
        "edge_graph" => extra("有向", "direction", "directed"),
        "matrix_neighbors" => extra("互选", "neighbor_mode", "mutual"),
        _ => {}
    }
    variants
}
#[derive(Default)]
struct Totals {
    inputs: usize,
    outputs: usize,
    params: usize,
    candidates: usize,
    direct: usize,
    default_direct: usize,
    insert: usize,
    active: BTreeSet<(String, String, bool)>,
}
fn pairs(ws: &Workspace, csv: &mut Csv, t: &mut Totals) -> Result<()> {
    for d in ws.node_definitions.iter().filter(|d| !d.outputs.is_empty()) {
        for other in ws.node_definitions.iter().filter(|d| !d.inputs.is_empty()) {
            let mut g = Workflow::default();
            g.add(d, Position::default());
            g.add(other, Position::default());
            let from = mode(&g.nodes[0]);
            let to = mode(&g.nodes[1]);
            for output in &d.outputs {
                for input in &other.inputs {
                    let compatible = ws.port_compatibility.can_link(output, input);
                    let mut choices = vec![];
                    let mut possible = false;
                    let mut direct = false;
                    let mut insert = false;
                    for (left, source) in &from {
                        for (right, target) in &to {
                            let result = match g.connection_route(ws, source, output, target, input)
                            {
                                Ok(ConnectionRoute::Direct) => {
                                    possible = true;
                                    direct = true;
                                    "直接".to_owned()
                                }
                                Ok(ConnectionRoute::InsertTokenizer) => {
                                    possible = true;
                                    insert = true;
                                    "先添加分词".to_owned()
                                }
                                Ok(ConnectionRoute::ViaTokenizer(_)) => {
                                    possible = true;
                                    insert = true;
                                    "经分词".to_owned()
                                }
                                Err(e) => format!("受限 · {e}"),
                            };
                            if choices.is_empty() || result != choices[0] {
                                choices.push(if choices.is_empty() {
                                    result
                                } else {
                                    format!("{left} / {right} → {result}")
                                });
                            }
                        }
                    }
                    if !compatible && !possible {
                        continue;
                    }
                    if possible {
                        t.active
                            .insert((d.kind.clone(), output.port_id.clone(), false));
                        t.active
                            .insert((other.kind.clone(), input.port_id.clone(), true));
                    }
                    csv.write_record([
                        d.kind.as_str(),
                        &output.port_id,
                        &other.kind,
                        &input.port_id,
                        if compatible { "是" } else { "否" },
                        &choices[0],
                        &choices[1..].join("　"),
                    ])?;
                    t.candidates += 1;
                    t.direct += usize::from(direct);
                    t.default_direct += usize::from(choices[0] == "直接");
                    t.insert += usize::from(insert);
                }
            }
        }
    }
    Ok(())
}
fn parameters(d: &CatalogEntry, w: &mut Csv, t: &mut Totals) -> Result<[usize; 3]> {
    let cfg = d.initial_config(&Corpus::default());
    let inputs = cfg
        .as_object()
        .context("节点初始化失败")?
        .iter()
        .map(|(k, v)| (k.as_str(), string(v)))
        .collect::<BTreeMap<_, _>>();
    let mut tiers = [0usize; 3];
    for p in &d.params {
        let id = &p.param_id;
        let tier = parameter_tier(&d.kind, id);
        let state = match parameter_state(&d.kind, id, |k| {
            inputs.get(k).map(String::as_str).unwrap_or_default()
        }) {
            ParameterState::Shown => "显示".to_owned(),
            ParameterState::Hidden => "隐藏".to_owned(),
            ParameterState::Requires(k, v) => format!("例如先选 {k} = {v}"),
            ParameterState::NeedsInput(k, v) => format!("依赖 {k} · {v}"),
        };
        let on_insert = match (d.kind.as_str(), id.as_str()) {
            ("technology_indicators", "indicator_current_year") => {
                "按语料最大年份，缺年份时固定添加时的年份".to_owned()
            }
            _ => cfg[id].to_string(),
        };
        w.write_record([
            d.kind.as_str(),
            id,
            &p.label,
            &p.kind,
            tier.label(),
            &p.default_value.to_string(),
            &on_insert,
            &state,
            &serde_json::to_string(&p.options)?,
            &p.description,
        ])?;
        tiers[tier as usize] += 1;
        t.params += 1;
    }
    Ok(tiers)
}

#[test]
fn current_node_inventory() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = path.join("docs/node-audit/current");
    let temp = tempfile::tempdir()?;
    let mut session = Session::new(Config {
        resources: path.join("resources"),
        workspace: temp.path().join("work"),
    });
    let ws = session
        .execute(Action::LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .context("节点目录为空")?;
    let mut baseline = BTreeMap::new();
    for record in csv::Reader::from_path(out.with_file_name("mapping.csv"))?.records() {
        let row = record?;
        baseline.insert(row[0].to_owned(), row[1].to_owned());
    }
    ensure!(
        baseline.len() == 63 && ENTRIES.len() == ws.node_definitions.len(),
        "基线或工作台缺少节点"
    );
    let mut t = Totals::default();
    let mut connections = sheet([
        "上游节点",
        "输出",
        "下游节点",
        "输入",
        "类型兼容",
        "默认行为",
        "其他模式改变结论时的上游 / 下游",
    ])?;
    pairs(&ws, &mut connections, &mut t)?;
    let mut nodes = sheet([
        "分区",
        "节点",
        "工作台名称",
        "基线名称",
        "目的",
        "示例",
        "输入摘要",
        "输出摘要",
        "基础",
        "高级",
        "专家",
        "检索词",
        "说明",
    ])?;
    let mut params = sheet([
        "节点",
        "字段",
        "名称",
        "类型",
        "参数层级",
        "目录默认",
        "空语料添加",
        "默认条件",
        "选项",
        "说明",
    ])?;
    let mut ports = sheet([
        "节点",
        "方向",
        "端口",
        "名称",
        "类型",
        "允许多连",
        "默认启用",
        "存在候选",
        "目录属性",
    ])?;
    let mut index = String::new();
    let mut covered = BTreeSet::new();
    for group in GROUPS {
        writeln!(
            index,
            "\n## {}\n\n{}。\n\n|节点|标识|用途|参数数|来源|\n|---|---|---|---:|---|",
            group.label, group.summary
        )?;
        for card in ENTRIES.iter().filter(|c| c.group == group.id) {
            let d = ws.definition(card.kind).context("节点卡没有对应定义")?;
            ensure!(covered.insert(&d.kind), "重复的卡片");
            let [basic, advanced, expert] = parameters(d, &mut params, &mut t)?;
            let old = baseline.remove(card.kind);
            let origin = if old.is_some() { "延续" } else { "新增" };
            nodes.write_record([
                group.label,
                card.kind,
                card.title,
                old.as_deref().unwrap_or("新增"),
                card.summary,
                card.example(),
                card.input,
                card.output,
                &basic.to_string(),
                &advanced.to_string(),
                &expert.to_string(),
                card.aliases,
                &d.description,
            ])?;
            writeln!(
                index,
                "|{}|`{}`|{}|{}|{origin}|",
                card.title,
                card.kind,
                card.summary,
                d.params.len()
            )?;
            let mut g = Workflow::default();
            g.add(d, Position::default());
            for (inlet, list) in [(true, &d.inputs), (false, &d.outputs)] {
                for p in list {
                    let multiple = if !inlet {
                        "—"
                    } else if p.extra.get("allow_multiple") == Some(&Value::Bool(true)) {
                        "是"
                    } else {
                        "否"
                    };
                    let enabled = g.nodes[0].port_enabled(&p.port_id);
                    let candidate = t
                        .active
                        .contains(&(d.kind.clone(), p.port_id.clone(), inlet));
                    ensure!(
                        candidate
                            || (!inlet
                                && p.port_id == "artifact"
                                && card.kind.starts_with("save_")),
                        "{} 的端口 {} 未找到候选",
                        card.kind,
                        p.port_id
                    );
                    ports.write_record([
                        card.kind,
                        if inlet { "输入" } else { "输出" },
                        &p.port_id,
                        &p.label,
                        &p.port_type,
                        multiple,
                        if enabled { "是" } else { "否" },
                        if candidate { "是" } else { "否" },
                        &serde_json::to_string(&p.extra)?,
                    ])?;
                }
            }
            t.inputs += d.inputs.len();
            t.outputs += d.outputs.len();
        }
    }
    ensure!(baseline.is_empty(), "原节点未能映射到现有工作台");
    let kinds = covered.len();
    let message = format!(
        "{} 个分区，{kinds} 个节点，{} 个输入、{} 个输出，{} 个参数声明。",
        GROUPS.len(),
        t.inputs,
        t.outputs,
        t.params
    );
    let routes = format!(
        "共比对 {} 对端口，列出 {} 个类型兼容或可经分词连接的组合。默认配置有 {} 对可以直接连接，另有 {} 对改动设置后可以直接连接，{} 对需要分词，{} 对虽通过基础类型检查但受来源或角色限制。",
        t.inputs * t.outputs,
        t.candidates,
        t.default_direct,
        t.direct - t.default_direct,
        t.insert,
        t.candidates - t.direct - t.insert
    );
    println!("{message} {routes}");
    let header = format!(
        r##"# 工作台内置节点实表

{} 这里按工作台选择器排序。基线的 63 个标识继续保留，名称调整、计算口径和新增的独立路径见[新旧对照](../implementation.md)。此表统计内置节点，不计用户安装的插件、组件或结果页专用的控件。

- [节点](nodes.csv)列出工作台名称、旧名称、输入、输出、用途、示例、检索词及分层参数数。
- [参数](parameters.csv)区分目录默认值、空语料添加时的初值、参数层级及初始选项下的可见条件。表中只计配置声明，复合表单会把抽样依据、勾选文档、词表选择、面板顺序等进一步展开。层级逐层叠加。依赖列举一种启用方式。实际列、词表、模型、连线和语料建议以节点检查为准。参见[插入建议](../../../crates/textflow-core/src/workflow/defaults.rs)和[运行解释](../../../crates/textflow-core/src/native/pipeline/binding/parameters.rs)。
- [端口](ports.csv)列出每个端口的类型、初始开关、是否支持多个上游以及能否找到使用者或生产者。输出允许分叉。
- [连接](connections.csv)逐对调用编辑器的连线判定。{}两个同类节点也按不同实例检查。没有候选的类型冲突省略。这里只判断空白图上的第一根线。已有连线还要检查环、占用、网络的共同来源及互斥输入。执行前另查列名、单位、内容和审批。

“默认”取刚放上画布的设置。“表格”把条件路由切换到表格字段。“有向”显式选择起点指向终点。“互选”将逐个列出的近邻改为双方互选。最后一列只列出判定变化的组合，顺序为上游模式和下游模式。可直接接线不代表已经确定研究含义，例如“关系表建图”仍需选择方向。

在仓库根目录用 `cargo test --locked -p textflow-studio --features capture current_node_inventory -- --nocapture` 校验。要随目录变更更新清单，运行同一命令时临时设置环境变量 `TEXTFLOW_REFRESH_NODE_AUDIT=1`，检查差异后清除。生成器使用空白临时工作区，不读取个人项目。
"##,
        message, routes
    );
    save(&out.join("nodes.csv"), nodes.into_inner()?)?;
    save(&out.join("parameters.csv"), params.into_inner()?)?;
    save(&out.join("ports.csv"), ports.into_inner()?)?;
    save(&out.join("connections.csv"), connections.into_inner()?)?;
    save(
        &out.join("README.md"),
        format!("{header}{index}").into_bytes(),
    )
}
