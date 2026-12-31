//! Table-only graphs and views appended to a text graph share the same typed
//! mapping, export sinks, archive, transaction and original workflow schema.
use super::{Plan, check, history, outputs, plan::SINKS, store};
use crate::{
    model::{Progress, field},
    views::is_view,
    workflow::Node,
};
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{collections::HashMap, io::Read, time::Instant};
use textflow_compute::{
    RunControl,
    frame::{Frame, Origin},
};
use textflow_files::Sheet;

const MAX_ROWS: usize = 100_000;
const MAX_BYTES: usize = 32 << 20;

pub(super) fn validate(plan: &Plan) -> Result<()> {
    let standalone = plan.table_only();
    for node in plan.ordered() {
        let kind = node.node_type.as_str();
        if standalone
            && !is_view(kind)
            && !SINKS.contains(&kind)
            && !super::plan::is_table_step(node)
        {
            return Err(check::failure(
                node,
                "这个步骤需要语料输入，可在本图添加语料分支，再连接两边的结果表。".into(),
            ));
        }
        if !is_view(kind) && !plan.inputs(node).any(|(s, _, _)| is_view(&s.node_type)) {
            continue;
        }
        if !super::plan::is_table_step(node) && !matches!(kind, "select_documents" | "focus_terms")
        {
            validate_node(plan, node).with_context(|| check::At(node.node_id.clone()))?;
        }
    }
    Ok(())
}

fn frame_ports(plan: &Plan, node: &Node) -> &'static [&'static str] {
    let kind = node.node_type.as_str();
    if textflow_compute::frame::binary(kind) {
        &["left_table_in", "right_table_in"]
    } else if kind == "network_chart"
        && (node.config["plot_mode"] == "fixed" || plan.inputs(node).any(|v| v.2 == "vertices_in"))
    {
        &["table_in", "vertices_in"]
    } else {
        &["table_in"]
    }
}

fn validate_node(plan: &Plan, node: &Node) -> Result<()> {
    let c = &node.config;
    let kind = node.node_type.as_str();
    let mut links = plan.inputs(node);
    if SINKS.contains(&kind) {
        for (s, _, _) in links.filter(|(s, _, _)| is_view(&s.node_type)) {
            ensure!(!s.bypassed(), "「{}」的上游已停用", node.label);
            ensure!(
                !matches!(kind, "save_png" | "save_svg")
                    || matches!(
                        s.node_type.as_str(),
                        "word_cloud" | "ranking_chart" | "compose_report"
                    )
                    || textflow_compute::frame::object::operation(&s.node_type)
                        .is_some_and(|o| o.role == "Figure"),
                "请先连接可绘图的视图节点，再导出图片"
            );
        }
        return Ok(());
    }
    let expected = match kind {
        "table_input" => "source_rows",
        "map_terms" => "weighted_terms",
        "word_cloud" => "term_cloud",
        "ranking_chart" => "term_ranking",
        "compose_report" => "report_panels",
        _ => textflow_compute::frame::output(kind).context("请使用能读取数据表的节点")?,
    };
    ensure!(
        node.outputs.len() == 1 && node.outputs[0].port_id == expected,
        "「{}」的输出端口已损坏",
        node.label
    );
    if kind == "compose_report" {
        return panels::validate(plan, node);
    }
    if textflow_compute::frame::output(kind).is_some() {
        let ports = frame_ports(plan, node);
        for port in ports {
            let mut bound = plan.inputs(node).filter(|(_, _, p)| p == port);
            ensure!(
                bound.next().is_some_and(|(s, _, _)| !s.bypassed()) && bound.next().is_none(),
                "「{}」请为 {port} 连接一张已启用的表",
                node.label
            );
        }
        ensure!(links.count() == ports.len(), "请检查表格输入数量");
        return Ok(());
    }
    if kind == "table_input" {
        ensure!(links.next().is_none(), "数据表输入不能有上游");
        let text = field(c, "table_text");
        ensure!(
            text.trim().is_empty() != field(c, "artifact_id").trim().is_empty(),
            "请在「数据表输入」中选择一张历史表或粘贴带列名的表格，两种来源只能用一种"
        );
        crate::views::history_indices(c)?;
        if !text.trim().is_empty() {
            crate::views::pasted_columns(text)?;
        }
        return Ok(());
    }
    let (source, port, inlet) = links
        .next()
        .with_context(|| format!("「{}」还没有输入，请先连接上游", node.label))?;
    ensure!(
        links.next().is_none() && !source.bypassed(),
        "「{}」需要一个已启用的输入",
        node.label
    );
    if kind == "map_terms" {
        ensure!(
            inlet == "table_in"
                && !SINKS.contains(&source.node_type.as_str())
                && !matches!(
                    port,
                    "corpus"
                        | "token_corpus"
                        | "filtered_token_corpus"
                        | "clean_corpus"
                        | "normalized_corpus"
                        | "dictionary_set"
                ),
            "请连接含词项和权重的结果表"
        );
        for k in ["term_field", "weight_field"] {
            ensure!(!field(c, k).trim().is_empty(), "请指定词项和权重列名");
        }
        ensure!(
            field(c, "term_field").trim() != field(c, "weight_field").trim(),
            "词项和权重必须指定不同的列"
        );
        ensure!(
            ![
                field(c, "term_field").trim(),
                field(c, "weight_field").trim()
            ]
            .contains(&field(c, "term_group_field").trim()),
            "请选择单独的类别列，或清空类别按词项合并"
        );
        ensure!(
            matches!(field(c, "combine"), "sum" | "max" | "reject"),
            "请选择重复词的处理方式"
        );
        ensure!(
            c["minimum"].as_f64().is_some_and(|v| v >= 0.),
            "最低权重必须是非负数"
        );
    } else {
        ensure!(
            source.node_type == "map_terms" && port == "weighted_terms" && inlet == "terms_in",
            "请先用「映射词项与权重」指定两列"
        );
        crate::figure::Publication::from_config(c)?;
        let max = if kind == "word_cloud" { 160 } else { 16 };
        ensure!(
            c["view_limit"]
                .as_u64()
                .is_some_and(|n| (1..=max).contains(&n)),
            "「{}」展示数量应为 1 到 {max}",
            node.label
        );
        ensure!(
            matches!(field(c, "palette"), "ocean" | "earth" | "ink"),
            "未知配色方案"
        );
        ensure!(
            (1..=32).contains(&field(c, "view_title").trim().chars().count()),
            "图名应为 1 到 32 个字符"
        );
    }
    Ok(())
}

pub(super) fn parse_table(text: &str) -> Result<Vec<Value>> {
    let (mut reader, columns) = crate::views::pasted_reader(text)?;
    let mut data = vec![];
    for row in reader.records() {
        ensure!(
            data.len() < MAX_ROWS && (data.len() + 1) * columns.len() <= 500_000,
            "表格超过 10 万行或 50 万个单元格"
        );
        let row = row.with_context(|| format!("数据行 {} 的列数与首行不一致", data.len() + 1))?;
        data.push(Value::Object(
            columns
                .iter()
                .cloned()
                .zip(row.iter().map(Value::from))
                .collect(),
        ));
    }
    ensure!(!data.is_empty(), "请在列名下方粘贴数据行");
    Ok(data)
}

fn source(db: &Connection, c: &Value) -> Result<Vec<Value>> {
    let id = field(c, "artifact_id");
    if id.is_empty() {
        return parse_table(field(c, "table_text"));
    }
    // Source IDs resolve strictly inside the open project. Never follow a path in a saved graph.
    let (size, bytes): (i64, Vec<u8>) = db
        .query_row(
            "SELECT row_count,payload_json_gz FROM artifacts
         WHERE kind='table' AND artifact_id=?1 AND row_count BETWEEN 0 AND ?2
         AND length(payload_json_gz)<=?3",
            rusqlite::params![id, MAX_ROWS as i64, MAX_BYTES as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .context("本项目中没有这张历史表，或表格超过 10 万行或 32 MiB，请重新选择")?;
    let mut data = vec![];
    flate2::read::GzDecoder::new(bytes.as_slice())
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= MAX_BYTES, "历史表解压超过 32 MiB，请缩小范围");
    let raw: Vec<Value> = serde_json::from_slice(&data)?;
    ensure!(
        raw.len() == size as usize && raw.iter().all(Value::is_object),
        "历史表行数或结构不符"
    );
    Ok(raw)
}

#[cfg(test)]
fn map_rows(rows: &[Value], cfg: &Value, control: &RunControl) -> Result<Vec<Value>> {
    Ok(map_frame(&Frame::from_rows(rows.to_vec())?, cfg, control)?.rows)
}
fn map_frame(input: &Frame, cfg: &Value, control: &RunControl) -> Result<Frame> {
    let rows = &input.rows;
    let term = field(cfg, "term_field").trim();
    let weight = field(cfg, "weight_field").trim();
    let minimum = cfg["minimum"].as_f64().context("缺少最低权重")?;
    input.require(term)?;
    input.require(weight)?;
    let category = field(cfg, "term_group_field").trim();
    if !category.is_empty() {
        input.require(category)?;
    }
    let mut group_numeric = None;
    let mut sums = HashMap::<(&str, std::borrow::Cow<'_, str>), (f64, Vec<Origin>)>::new();
    for (i, row) in rows.iter().enumerate() {
        if i % 512 == 0 {
            control.check()?;
        }
        let index = i + 1;
        let label = row[term]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .with_context(|| {
                format!("第 {index} 行缺少文本列「{term}」或内容为空，请检查字段映射")
            })?;
        let v = &row[weight];
        let n = v
            .as_f64()
            .or_else(|| v.as_str()?.trim().parse::<f64>().ok())
            .filter(|x| x.is_finite() && *x >= 0.)
            .with_context(|| format!("第 {index} 行「{weight}」不是有效的非负数，请核对权重列"))?;
        let group = if category.is_empty() {
            std::borrow::Cow::Borrowed("")
        } else {
            let cell = &row[category];
            let value = match cell {
                Value::String(s) if !s.trim().is_empty() => std::borrow::Cow::Borrowed(s.trim()),
                Value::Number(n) => {
                    let mut s = n.to_string();
                    if s.ends_with(".0") {
                        s.truncate(s.len() - 2);
                    }
                    if s == "-0" {
                        s = "0".to_string();
                    }
                    std::borrow::Cow::Owned(s)
                }
                _ => anyhow::bail!("第 {index} 行「{category}」缺少类别，请先填补或筛选。"),
            };
            ensure!(
                *group_numeric.get_or_insert(cell.is_number()) == cell.is_number(),
                "第 {index} 行「{category}」混用了数字和文字，请先转换为同一类型。"
            );
            value
        };
        let e = sums.entry((label, group)).or_default();
        ensure!(
            e.1.is_empty() || cfg["combine"] != "reject",
            "第 {index} 行词项与第 {} 行重复",
            e.1[0].1 + 1
        );
        e.0 = if cfg["combine"] == "max" {
            e.0.max(n)
        } else {
            e.0 + n
        };
        ensure!(e.0.is_finite(), "第 {index} 行合计超出数值范围");
        e.1.push(Origin(0, i));
    }
    let groups = sums.len();
    let zero = sums.values().filter(|v| v.0 == 0.).count();
    let mut sorted = sums
        .into_iter()
        .filter(|(_, v)| v.0 > 0. && v.0 >= minimum)
        .collect::<Vec<_>>();
    sorted.sort_unstable_by(|a, b| b.1.0.total_cmp(&a.1.0).then(a.0.cmp(&b.0)));
    ensure!(
        !sorted.is_empty(),
        "没有满足门槛的正权重，请检查权重列和最低权重"
    );
    let mut out = Frame::new(
        [
            "term",
            "weight",
            "source_count",
            "first_row",
            "term_group",
            "group_order",
        ]
        .map(str::to_string)
        .to_vec(),
        vec![],
    )?;
    let mut order = HashMap::new();
    for ((label, group), (value, origins)) in sorted {
        let slot = if group.is_empty() {
            0
        } else {
            let next = order.len() + 1;
            *order.entry(group.clone()).or_insert(next)
        };
        out.push(json!({"term":label,"weight":value,"source_count":origins.len(),"first_row":origins[0].1+1,
            "term_group":group,"group_order":slot}),origins)?;
    }
    out.audit = json!({"merged_count":rows.len()-groups,"zero_weight_terms":zero,"below_minimum":groups-out.rows.len()-zero,"combine":cfg["combine"],"term_group_field":category,"groups":order.len()});
    Ok(out)
}

mod checkpoints;
pub(super) use checkpoints::Checkpoints;
mod evaluation;
mod metrics;
mod panels;
mod presentation;
use evaluation::View;
pub(super) use evaluation::{
    Problems, evaluate,
    inputs::{Inputs, prepare, prerequisites},
};

pub(super) fn run(
    checkpoints: Checkpoints,
    db: &Connection,
    m: &mut Value,
    target: &outputs::Delivery<'_>,
    archive: &mut history::ArchiveCache,
    variant: &Value,
    emit: &mut dyn FnMut(Progress),
) -> Result<Value> {
    let plan = target.plan;
    let key = plan
        .access
        .as_ref()
        .context("请打开表格所属项目")?
        .1
        .as_str();
    let clock = Instant::now();
    let started = store::now()?;
    let check = || target.control.check();
    let run_id = target.run;
    let graph = &plan.graph;
    let digest = graph.snapshot_hash()?;
    super::notify(emit, 0.1, "读取数据表并检查列名", plan);
    let incremental = checkpoints.incremental;
    let evaluated = evaluate(plan, db, None, target.control, checkpoints)?;
    let views = &evaluated.views;
    let sheets = views.iter().map(View::sheet).collect::<Result<Vec<_>>>()?;
    let input = views
        .iter()
        .filter(|v| v.key.starts_with("source_rows"))
        .map(|v| v.frame.rows.len())
        .sum::<usize>();
    let mut files = textflow_files::Report {
        title: target.title,
        summary: vec![("输入数据行", input.to_string())],
        notes: vec![
            "从数据表生成，不执行分词或模型计算。各图的统计范围、缺值与合并方式请查对应运行记录。"
                .into(),
        ],
        sheets,
    };
    files
        .notes
        .extend(views.iter().filter_map(View::study_note));
    plan.name_measures(&mut files.sheets);
    for sheet in &mut files.sheets {
        sheet.set_checkpoint(&check);
    }
    let mut tables = archive.pack(key, incremental, &evaluated.archive(&files.sheets))?;
    evaluated.attach(&mut tables)?;
    super::notify(emit, 0.72, "生成表格与图形", plan);
    let exports = outputs::write(target, &files, false, &evaluated.problems)?;
    let mut records = vec![];
    let bindings = plan.bindings();
    for n in plan.ordered() {
        let mut previews = json!({});
        let mut summary = vec![];
        let mut elapsed = 0.;
        if let Some(e) = exports.iter().find(|e| e.node == n.node_id) {
            elapsed = e.elapsed;
            previews["artifact"] =
                json!({"kind":"export","row_count":e.files.len(),"rows":e.files});
            summary.push(format!("{} 个文件", e.files.len()));
        } else {
            for port in &n.outputs {
                let k = plan.result_key(n, &port.port_id);
                if let Some(v) = views.iter().find(|v| v.key == k) {
                    elapsed = v.elapsed;
                    summary.push(format!("{} · {} 行", v.label, v.frame.rows.len()));
                    previews[&port.port_id] = json!({"kind":"table","row_count":v.frame.rows.len(),"rows":&v.frame.rows[..5.min(v.frame.rows.len())]});
                }
            }
        }
        records.push(json!({"node_id":n.node_id,"node_type":n.node_type,"label":n.label,"status":"completed",
            "timing_scope":"node","duration_ms":elapsed,"cache_hit":false,"output_ports":previews.as_object().unwrap().keys().collect::<Vec<_>>(),
            "output_summary":summary.join("，"),"output_previews":previews,"binding":bindings.nodes[&n.node_id]}));
    }
    let mut params = json!({"workflow_id":graph.workflow_id,"workflow_hash":digest,"workflow_definition":graph,"runtime_profile":{"execution_mode":"table","version":env!("CARGO_PKG_VERSION")}});
    plan.snapshot_scope(&mut params);
    store::atomic(&target.dir.join("params_snapshot.json"), &params)?;
    let count = exports.iter().map(|e| e.files.len()).sum::<usize>();
    let mut run = json!({"run_id":run_id,"project_id":key,"workflow_id":graph.workflow_id,"workflow_name":graph.name,"workflow_hash":digest,
        "workflow_version":graph.meta.get("version"),"started_at":started,"ended_at":store::now()?,"status":"completed","warnings":[],"errors":[],
        "params_snapshot_path":format!("runs/{run_id}/params_snapshot.json"),"processed_document_count":0,"run_scope_summary":format!("数据表 · {input} 行"),
        "recipe_id":"table_views","run_mode":if incremental {"incremental"} else {"full"},"output_summary":format!("{} 张表 · {count} 个文件",tables.len()),
        "logs":[{"timestamp":started,"level":"info","step":"数据表","message":format!("从 {input} 行生成 {count} 个文件，未运行文本分析")}],
        "node_runs":records,"execution_plan":{"version":2,"mode":"table","workflow_hash":digest,"input_rows":input,"project_name":target.title,
        "batches":plan.batches_json(),"total_compute_ms":0.0,"report_notes":files.notes,"io":{}}});
    for name in [
        "experiment_id",
        "experiment_name",
        "variant_label",
        "variant_index",
        "variant_overrides",
    ] {
        if let Some(value) = variant.get(name) {
            run[name] = value.clone();
        }
    }
    for v in views {
        run["execution_plan"]["operations"][format!("@{}", v.node)] = json!(v.operation());
    }
    plan.omitted_records(&mut run);
    evaluated.problems.annotate(&mut run);
    super::memo::record_reuse(&mut run, crate::model::rows(&m["run_history"]));
    plan.describe_scope(&mut run);
    let status = run["status"].clone();
    target.control.check()?;
    target.control.publish()?;
    history::persist(db, m, &mut run, plan, &tables, &exports)?;
    run["execution_plan"]["elapsed_ms"] = json!(history::ms(clock.elapsed().as_secs_f64() * 1000.));
    history::save_logs(target.dir, &run)?;
    m["run_history"]
        .as_array_mut()
        .context("找不到运行记录")?
        .push(run);
    m["incremental_state"] = json!({});
    Ok(
        json!({"run_id":run_id,"project_id":key,"processed_document_count":0,"status":status,"targeted":plan.target.is_some()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn term_categories_do_not_conflate_text_and_number_or_sort_order() -> Result<()> {
        let control = RunControl::default();
        let cfg = json!({"term_field":"name","weight_field":"w","combine":"reject","minimum":0,"term_group_field":"g"});
        let row = |group: Value| json!({"name":"x","w":5,"g":group});
        let input = vec![row(json!(2)), row(json!(1))];
        let a = map_rows(&input, &cfg, &control)?;
        assert_eq!(a[0]["term_group"], "1");
        assert_eq!(a[1]["term_group"], "2");
        assert_eq!(a[0]["group_order"], 1);
        for value in [
            Value::Null,
            json!(""),
            json!("1"),
            json!({}),
            json!(2),
            json!(2.0),
        ] {
            assert!(map_rows(&[row(json!(2)), row(value)], &cfg, &control).is_err());
        }
        Ok(())
    }
    #[test]
    fn duplicate_weight_policy_and_quoted_cells_are_reproducible() -> Result<()> {
        let data = parse_table("\u{feff}term,tf\n\"a,b\",2\nX,4\n\"a,b\",3")?;
        let control = RunControl::default();
        let mut cfg = json!({"term_field":"term","weight_field":"tf","combine":"sum","minimum":4});
        let rows = map_rows(&data, &cfg, &control)?;
        assert_eq!(
            rows[0],
            json!({"term":"a,b","weight":5.,"source_count":2,"first_row":1,"term_group":"","group_order":0})
        );
        cfg["combine"] = "max".into();
        assert_eq!(map_rows(&data, &cfg, &control)?.len(), 1);
        cfg["combine"] = "reject".into();
        assert!(map_rows(&data, &cfg, &control).is_err());
        assert_eq!(
            parse_table("x\ny\nz")?,
            [json!({"x":"y"}), json!({"x":"z"})]
        );
        for text in ["x,x\n1,2", "x\ny,z", "term,tf\nhi,3,4"] {
            assert!(parse_table(text).is_err());
        }
        for value in ["NaN", "inf", "-1", ""] {
            let table = parse_table(&format!("term\ttf\nx\t{value}"))?;
            assert!(map_rows(&table, &cfg, &control).is_err());
        }
        Ok(())
    }
}
