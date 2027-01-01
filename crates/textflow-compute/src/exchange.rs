//! UTF-8 JSON is the lossless format. CSV output is spreadsheet-friendly,
//! including formula-leading text and multiline sources.
mod input;
mod methods;
mod selection;
pub use selection::{
    ExportSelection, QuickScope, export_rows, export_selected_cancellable, export_selected_files,
};
mod semantic;
use crate::{
    Document, Query, Report, Tables,
    resources::{self, Budget},
};
use anyhow::{Context, Result};
pub use input::JsonBudget;
pub use methods::operation_notes as lexical_notes;
pub use methods::{method_note, operation_notes};
pub use semantic::semantic_notes;
use textflow_files::{Cell, Formats, Sheet};

use serde_json::{Value, json};
use std::{
    fs::File,
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
};

// A streaming JSON deserializer pulls individual bytes. Never send those
// directly to an inflater. Most requests fit in a small prefix and benefit
// from slice parsing. Beyond this budget keep the rest of the stream lazy.
pub fn read_request(input: impl Read) -> Result<Query> {
    read_request_with_budget(input, Budget::system(resources::memory()))
}

pub fn read_request_with_budget(input: impl Read, budget: Budget) -> Result<Query> {
    // A UTF-8 BOM must be entirely within the fast prefix.
    let limit = JsonBudget::new(budget).window(16 << 20).max(3);
    buffered_request(input::measured(input, budget), limit)
}

fn buffered_request(mut input: impl Read, limit: usize) -> Result<Query> {
    let mut bytes = Vec::new();
    (&mut input).take(limit as u64).read_to_end(&mut bytes)?;
    let data = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    if bytes.len() < limit {
        return Ok(serde_json::from_slice(data)?);
    }
    Ok(serde_json::from_reader(BufReader::with_capacity(
        128 << 10,
        data.chain(input),
    ))?)
}

pub fn load(path: &Path) -> Result<Query> {
    load_with_budget(path, Budget::system(resources::memory()))
}

pub fn load_with_budget(path: &Path, budget: Budget) -> Result<Query> {
    let ext = path
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "gz"
        && path
            .file_stem()
            .is_some_and(|s| s.to_string_lossy().to_lowercase().ends_with(".json"))
    {
        let input = BufReader::with_capacity(128 << 10, File::open(path)?);
        return read_request_with_budget(flate2::bufread::MultiGzDecoder::new(input), budget)
            .context("无法读取运行请求快照");
    }
    let documents = if ext == "json" {
        let file = File::open(path).with_context(|| format!("无法读取 {}", path.display()))?;
        let mut bytes = Vec::new();
        input::measured(file, budget).read_to_end(&mut bytes)?;
        let data = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
        let guard = JsonBudget::new(budget);
        // Raw arrays and single unstructured records are also valid imports.
        // A typed request should not build an intermediate tree of all rules.
        let typed_error = if data.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{') {
            match guard.decode::<Query>(data) {
                Ok(query) => return Ok(query),
                Err(err) if err.is_io() => return Err(err.into()),
                Err(err) => Some(err),
            }
        } else {
            None
        };
        let textflow_files::UniqueKeyJson(parsed) = guard
            .decode(data)
            .with_context(|| format!("读取 {} 失败", path.display()))?;
        if let Some(error) = typed_error
            && ["documents", "options", "stage"]
                .iter()
                .any(|key| parsed.get(key).is_some())
        {
            return Err(error.into());
        }
        // Map records straight to documents. Sparse rows never allocate a
        // null cell for every column another row happens to define.
        sparse_documents(textflow_files::sparse_json(parsed, usize::MAX)?, &ext)?
    } else if ext == "jsonl" {
        sparse_documents(textflow_files::sparse_jsonl(path, usize::MAX)?, &ext)?
    } else {
        dense_documents(textflow_files::read(path, usize::MAX)?, &ext)?
    };
    Ok(Query {
        documents,
        ..Default::default()
    })
}

/// Same year contract as Files, Core and metadata normalization; non-empty
/// unrecognized input fails with its row instead of inventing a year.
fn parse_year(cell: Option<&Value>, row: usize) -> Result<Option<i64>> {
    match cell.map(textflow_files::year_value) {
        Some(textflow_files::YearValue::Year(year)) => Ok(Some(year)),
        None | Some(textflow_files::YearValue::Empty) => Ok(None),
        Some(textflow_files::YearValue::Unrecognized) => {
            anyhow::bail!("第 {} 行年份无效", row + 2)
        }
    }
}

fn sparse_documents(records: textflow_files::SparseTable, ext: &str) -> Result<Vec<Document>> {
    let fields = &records.fields;
    let index = |names: &[&str]| {
        names.iter().find_map(|name| {
            fields
                .iter()
                .position(|s| s.trim().eq_ignore_ascii_case(name))
        })
    };
    let text = index(&[
        "raw_text", "abstract", "content", "text", "正文", "摘要", "AB", "summary",
    ])
    .context("缺少 raw_text、abstract、content、text、正文或摘要列")?;
    let title = index(&["title", "标题", "TI", "题名", "名称"]);
    let source = index(&["source", "来源", "SO"]);
    let institution = index(&["institution", "机构", "单位", "申请人"]);
    let year = index(&["year", "年份", "PY", "公开年"]);
    let id = index(&["doc_id", "id", "编号", "UT"]);
    let mapped = [Some(text), title, source, institution, year, id];
    // Preserve nonstandard fields (e.g. discipline, CPC and document type)
    // for metadata filters and research nodes when the input is a raw table.
    let extra = fields
        .iter()
        .enumerate()
        .filter(|(i, name)| !mapped.contains(&Some(*i)) && !name.trim().is_empty())
        .collect::<Vec<_>>();
    let mut documents = Vec::with_capacity(records.rows.len());
    for (i, mut row) in records.rows.into_iter().enumerate() {
        let get = |idx: Option<usize>| {
            idx.and_then(|j| row.get(&fields[j]))
                .map(textflow_files::value_text)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        };
        let title = get(title);
        let body = get(Some(text)).unwrap_or_default();
        let raw_text = match title.as_deref() {
            Some(t) if ext != "txt" && !body.is_empty() && t != body => {
                format!("{t}\n\n{body}")
            }
            Some(t) if ext != "txt" && body.is_empty() => t.to_owned(),
            _ => body,
        };
        let year = parse_year(year.and_then(|j| row.get(&fields[j])), i)?;
        let doc_id = get(id).unwrap_or_else(|| format!("doc-{}", i + 1));
        let source = get(source);
        let institution = get(institution);
        // Keep only the keys written on this row, including explicit nulls.
        let mut metadata = serde_json::Map::new();
        for (j, name) in &extra {
            if let Some(value) = row.remove(&fields[*j]) {
                metadata.insert(name.trim().to_owned(), value);
            }
        }
        documents.push(Document {
            doc_id,
            title,
            source,
            institution,
            raw_text: Some(raw_text.into()),
            year,
            metadata: if metadata.is_empty() {
                Value::Null
            } else {
                Value::Object(metadata)
            },
            ..Default::default()
        });
    }
    Ok(documents)
}

fn dense_documents(records: textflow_files::Table, ext: &str) -> Result<Vec<Document>> {
    let index = |names: &[&str]| {
        names.iter().find_map(|name| {
            records
                .fields
                .iter()
                .position(|s| s.trim().eq_ignore_ascii_case(name))
        })
    };
    let text = index(&[
        "raw_text", "abstract", "content", "text", "正文", "摘要", "AB", "summary",
    ])
    .context("缺少 raw_text、abstract、content、text、正文或摘要列")?;
    let title = index(&["title", "标题", "TI", "题名", "名称"]);
    let source = index(&["source", "来源", "SO"]);
    let institution = index(&["institution", "机构", "单位", "申请人"]);
    let year = index(&["year", "年份", "PY", "公开年"]);
    let id = index(&["doc_id", "id", "编号", "UT"]);
    // Preserve nonstandard fields (e.g. discipline, CPC and document type)
    // for metadata filters and research nodes when the input is a raw table.
    let mapped = [Some(text), title, source, institution, year, id];
    let extra = records
        .fields
        .iter()
        .enumerate()
        .filter(|(i, name)| !mapped.contains(&Some(*i)) && !name.trim().is_empty())
        .collect::<Vec<_>>();
    let documents = records
        .rows
        .into_iter()
        .enumerate()
        .map(|(i, row)| -> Result<Document> {
            let get = |idx: Option<usize>| {
                idx.and_then(|j| row.get(j))
                    .map(textflow_files::value_text)
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            };
            let title = get(title);
            let body = get(Some(text)).unwrap_or_default();
            let raw_text = match title.as_deref() {
                Some(t) if ext != "txt" && !body.is_empty() && t != body => {
                    format!("{t}\n\n{body}")
                }
                Some(t) if ext != "txt" && body.is_empty() => t.to_owned(),
                _ => body,
            };
            let year = parse_year(year.and_then(|j| row.get(j)), i)?;
            let metadata = if extra.is_empty() {
                Value::Null
            } else {
                Value::Object(
                    extra
                        .iter()
                        .filter_map(|(j, name)| {
                            row.get(*j).map(|v| (name.trim().to_owned(), v.clone()))
                        })
                        .collect(),
                )
            };
            Ok(Document {
                doc_id: get(id).unwrap_or_else(|| format!("doc-{}", i + 1)),
                title,
                source: get(source),
                institution: get(institution),
                raw_text: Some(raw_text.into()),
                year,
                metadata,
                ..Default::default()
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(documents)
}

pub fn summarize(report: &Report) -> Value {
    json!({"engine":report.engine,"version":report.version,"input_sha256":report.input_sha256,
        "stage":report.stage,"options":report.options,"document_count":report.document_count,
        "resources":report.resources, "preparation":report.preparation, "phrase_labels":report.phrase_labels,
        "token_count":report.token_count,"enabled_rules":report.enabled_rules,"batches":report.batches,
        "parallelism":report.parallelism,"parallel_branches":report.parallel_branches,"clusters":report.clusters,"duration_ms":report.duration_ms})
}

/// Keep exported sheet names identical for live and historical results.
pub fn table_label(key: &str) -> &str {
    if let Some(step) = crate::frame::Step::from_output(key) {
        return step.spec().title;
    }
    if let Some(title) = crate::semantic::title(key) {
        return title;
    }
    match key {
        "source_rows" => "输入数据表",
        "weighted_terms" => "词项与权重",
        "term_cloud" => "词云",
        "report_panels" => "报告面板",
        "trend_plot" => "年度趋势图",
        "scatter_plot" => "散点与投影图",
        "heatmap_plot" => "矩阵热图",
        "value_plot" => "分组条柱图",
        "distribution_plot" => "数值分布图",
        "network_plot" => "关系网络图",
        "flow_plot" => "两阶段流向图",
        "term_ranking" => "权重排行",
        "frequency_table" => "词频",
        "term_document_table" => "词与文档",
        "term_year_table" => "词与年份",
        "cooccurrence_table" => "词语共现",
        "similarity_table" => "相似文档",
        "selected_feature_terms" => "特征词",
        "keyword_result" => "关键词",
        "document_keyword_rows" => "逐篇关键词",
        "project_keyword_rows" => "项目关键词",
        "institution_keyword_cooccurrence" => "机构与关键词",
        "clustering_result" => "文档聚类",
        "keyword_cluster_result" => "关键词聚类",
        "document_group_summary" => "文档组概览",
        "institution_group_summary" => "机构分组口径",
        "topic_summary_table" => "主题概览",
        "institution_topic_cooccurrence" => "机构与主题",
        "audit_table" => "规则命中",
        "filtered_documents" => "过滤后词项",
        "text_documents" => "逐篇文本",
        "focused_documents" => "逐篇聚焦词项",
        "group_compare_table" => "分组比较",
        "keyness_table" => "关键性分析",
        "cluster_evaluation_table" => "聚类评估",
        "time_bucket_assignments" => "时间分桶",
        "document_fields" => "文档字段表",
        "split_assignments" => "语料切分",
        "conditional_route_summary" => "条件路由",
        "matched_table" => "匹配记录",
        "unmatched_table" => "未匹配记录",
        "joined_table" => "连接结果",
        "wasm_table" => "插件结果",
        "result_gate_summary" => "阈值判定",
        "passed_table" => "通过阈值",
        "blocked_table" => "未通过阈值",
        "review_gate_summary" => "复核判定",
        "approved_payload" => "已放行记录",
        "blocked_payload" => "待复核记录",
        "document_changes" => "文档去留记录",
        "metadata_audit_table" => "元数据修改",
        "focus_term_summary" => "聚焦词项",
        "topic_term_table" => "主题与词项",
        "document_topic_table" => "文档主题",
        "graph_node_table" => "网络节点",
        "graph_edge_table" => "网络连线",
        "graph_metric_table" => "网络指标",
        "community_table" => "社群划分",
        "main_path_table" => "主路径",
        "link_prediction_table" => "链接预测",
        "technology_indicator_table" => "技术指标",
        "technology_classification_table" => "技术分类",
        _ => crate::frame::object::OPS
            .iter()
            .find(|step| step.out == key)
            .map_or(key, |step| step.title),
    }
}
/// The graph editor and semantic wizard number additional nodes. Keep a
/// user-supplied suffix unless the entire label is the generated node name.
pub fn is_default_branch_label(base: &str, label: &str, ordinal: u64) -> bool {
    let title = table_label(base);
    if label.trim().is_empty() || label == title {
        return true;
    }
    let node = match base {
        "keyword_result" | "document_keyword_rows" | "project_keyword_rows" => "关键词提取",
        "semantic_keywords" | "semantic_search" | "semantic_rerank" => title,
        _ => return false,
    };
    let label = label.trim();
    label == node || (ordinal > 1 && label == format!("{node} · {ordinal}"))
}

pub fn sheets(t: &Tables) -> Result<Vec<Sheet<'_>>> {
    let mut sheets = base_sheets(t)?;
    for (key, instance) in &t.instances {
        let mut sheet = base_sheets(&instance.rows)?
            .into_iter()
            .find(|s| s.key == instance.base)
            .context("找不到分析分支结果")?;
        sheet.key = key;
        sheet.label = &instance.label;
        if let Some(declared) = t.declared_columns.get(key) {
            sheet.fields.clone_from(declared);
        }
        sheets.push(sheet);
    }
    Ok(sheets)
}
fn base_sheets(t: &Tables) -> Result<Vec<Sheet<'_>>> {
    macro_rules! sheet {
        ($name:ident) => {
            Sheet::typed(stringify!($name), table_label(stringify!($name)), &t.$name)?
        };
    }
    // These three relations commonly account for millions of rows. Pass
    // borrowed strings and numbers straight through to the CSV/XLSX writers.
    macro_rules! flat {
        ($name:ident, |$row:ident| {$($field:ident: $cell:expr),+ $(,)?}) => {
            Sheet::flat(stringify!($name), table_label(stringify!($name)), &t.$name,
                        [$(stringify!($field)),+], |$row| [$($cell),+])?
        };
    }
    // Keep the largest supported ranking. Validate the order directly on
    // the typed input, without turning every pair into a JSON object twice
    // (once for HTML and once for PNG). Custom unsorted data still gets a
    // complete ranking. Project keywords take precedence over doc coverage.
    let top = |count: usize, sorted: bool| {
        0..if sorted {
            count.min(textflow_files::ChartOptions::MAX_TOP_N)
        } else {
            count
        }
    };
    let freq = &t.frequency_table;
    let pairs = &t.cooccurrence_table;
    let words = &t.keyword_result;
    let project = words.iter().position(|r| r.scope == "project");
    let start = project
        .filter(|&i| {
            words[i..].iter().any(|r| {
                r.scope == "project" && !r.keyword.is_empty() && r.score.is_finite() && r.score > 0.
            })
        })
        .unwrap_or(0);
    let mut sheets = vec![
        sheet!(frequency_table)
            .with_chart_rows(top(freq.len(), freq.is_sorted_by(|a, b| a.tf >= b.tf))),
        flat!(term_document_table, |r| {
            term: Cell::Text(&r.term),
            doc_id: Cell::Text(&r.doc_id),
            title: Cell::Text(&r.title),
            year: r.year.map_or(Cell::Text(""), Cell::number),
            source: Cell::Text(&r.source),
            term_count_in_doc: Cell::number(r.term_count_in_doc),
            document_order: Cell::number(r.document_order),
        }),
        flat!(term_year_table, |r| {
            term: Cell::Text(&r.term),
            year: Cell::number(r.year),
            tf_in_year: Cell::number(r.tf_in_year),
            df_in_year: Cell::number(r.df_in_year),
            ratio_in_year: Cell::number(r.ratio_in_year),
        }),
        flat!(cooccurrence_table, |r| {
            term_a: Cell::Text(&r.term_a),
            term_b: Cell::Text(&r.term_b),
            cooccurrence_count: Cell::number(r.cooccurrence_count),
            document_support: Cell::number(r.document_support),
            count_unit: Cell::Text(r.count_unit),
            score: Cell::number(r.score),
            score_method: Cell::Text(r.score_method),
            unit_support_a: Cell::number(r.unit_support_a),
            unit_support_b: Cell::number(r.unit_support_b),
            total_units: Cell::number(r.total_units),
        })
        .with_chart_rows(top(
            pairs.len(),
            pairs.is_sorted_by(|a, b| a.cooccurrence_count >= b.cooccurrence_count),
        )),
        sheet!(similarity_table),
        sheet!(selected_feature_terms),
        sheet!(keyword_result).with_chart_rows(start..words.len()),
        sheet!(institution_keyword_cooccurrence),
        sheet!(clustering_result),
        sheet!(keyword_cluster_result),
        sheet!(topic_summary_table),
        sheet!(institution_topic_cooccurrence),
        sheet!(audit_table),
        sheet!(filtered_documents),
    ];
    for (&key, rows) in &t.extra {
        let mut sheet = Sheet::json(key, table_label(key), rows)?;
        if let Some(columns) = t.declared_columns.get(key) {
            sheet.fields.clone_from(columns);
        }
        sheets.push(sheet);
    }
    Ok(sheets)
}
pub fn analysis_report<'a>(
    report: &'a Report,
    title: &'a str,
) -> Result<textflow_files::Report<'a>> {
    Ok(scoped_report(
        report,
        title,
        QuickScope::Full,
        sheets(&report.tables)?,
    ))
}

fn scoped_report<'a>(
    report: &'a Report,
    title: &'a str,
    scope: QuickScope<'_>,
    selected: Vec<Sheet<'a>>,
) -> textflow_files::Report<'a> {
    let full = scope == QuickScope::Full;
    // A summary may request a table that is empty after row filtering.
    // Derive its notes from what is actually being written.
    let include = |kind: &str| {
        full || crate::analysis_outputs(kind)
            .iter()
            .any(|key| selected.iter().any(|sheet| sheet.key == *key))
    };
    let mut notes = vec![format!(
        "由 TextFlow Compute {} 生成。输入与参数的 SHA-256 摘要为 {}。",
        report.version, report.input_sha256
    )];
    let o = &report.options;
    if full {
        notes.extend(semantic_notes(
            report
                .operations
                .iter()
                .map(|(key, op)| (key.as_str(), &op.details)),
        ));
    }
    let keyword_tfidf = (include("keyword_extraction") || include("institution_keyword_analysis"))
        && report
            .operations
            .get("keyword_extraction")
            .is_some_and(|op| op.details["keyword_method"] == "tfidf");
    if report.batches.contains(&"tfidf")
        && (full
            || keyword_tfidf
            || [
                "feature_term_selection",
                "similarity_analysis",
                "document_clustering",
                "keyword_clustering",
                "topic_modeling",
                "institution_topic_analysis",
                "cluster_evaluation",
            ]
            .into_iter()
            .any(include))
    {
        notes.push("词项矩阵按平滑 TF-IDF 计算词权重。".into());
    }
    if full {
        notes.extend(operation_notes(
            report
                .operations
                .values()
                .map(|run| (run.method, &run.details)),
        ));
    } else {
        // Notes may quote a grouping value, a user-entered branch name or
        // a sample network path even after those tables have been removed.
        for (kind, run) in &report.operations {
            if include(kind)
                && let Some(body) = methods::compose(run.method, &run.details, |_| {
                    matches!(
                        kind.as_str(),
                        "institution_keyword_analysis" | "institution_topic_analysis"
                    )
                })
            {
                notes.push(format!("{}。{body}", run.method));
            }
        }
    }
    for (kind, label, cluster) in [
        ("document_clustering", "文档", &report.clusters.documents),
        ("keyword_clustering", "关键词", &report.clusters.terms),
    ] {
        if !include(kind) {
            continue;
        }
        if let Some(c) = cluster
            && c.groups == 0
        {
            notes.push(format!(
                "{label}没有可用于球面 K 均值聚类的向量，跳过 {} 个零向量，未执行拟合。",
                c.zero_rows
            ));
        } else if let Some(c) = cluster {
            notes.push(format!("{label}使用球面 K 均值聚类。计划 {} 组，实际 {} 组。跳过 {} 个零向量，执行 {} 轮，{}。",c.requested,c.groups,c.zero_rows,c.iterations,if c.converged{"已收敛"}else{"达到迭代上限"}));
        }
    }
    if include("document_clustering")
        && o.document_clusters
        && !report.tables.clustering_result.is_empty()
    {
        notes.push("文档散点图使用二维投影，仅供探索。".into());
    }
    for (label, kind) in [
        ("主题模型", "topic_modeling"),
        ("机构主题", "institution_topic_analysis"),
    ] {
        if include(kind)
            && let Some(op) = report.operations.get(kind)
        {
            let m = &op.details;
            if kind == "institution_topic_analysis" && m["input_port"] == "token_corpus_in" {
                notes.push("机构主题沿用旧版词项输入，直接对上游词项矩阵建模，不使用关键词聚类或文档聚类结果。".into());
            }
            if let Some(algorithm) = m["algorithm"].as_str() {
                notes.push(format!("{label}基于 TF-IDF 矩阵，用 {} 提取 {} 个主题。保留 {} 个特征，迭代 {} 轮，{}。{}",
                    algorithm.to_uppercase(),m["groups"],m["features"],m["iterations"],if m["converged"]==true {"已收敛"} else {"达到迭代上限"},
                    if label=="机构主题" {"每篇文档按主导主题归入机构统计，主题编号仅对应本模型。"} else {"主题词按模型权重排序。"}));
            }
        }
    }
    if include("institution_topic_analysis")
        && o.institution_topics
        && o.institution_topic_k.is_none()
    {
        notes.push(
            if o.institution_keyword_members {
                "机构主题沿用上游词簇。每篇文档在命中的每个词簇内只计一次，跨簇合计可超过文档总数。"
            } else {
                "机构主题根据文档簇汇总，使用各簇的代表词命名。"
            }
            .into(),
        );
    }
    if full
        && o.network
            .as_ref()
            .is_some_and(|n| n.main_path_mode.is_some())
    {
        notes.push(
            "共现骨干按无向最大生成森林提取。每行是一条连接，两个端点的次序不代表文献引证方向。"
                .into(),
        );
    }
    if include("technology_indicators")
        && let Some(t) = &o.technology
    {
        let end = t.indicator_current_year;
        let start = end + 1 - o.tuning.recent_years;
        notes.push(format!("技术指标以 {end} 为基准年，近期为 {start}–{end}，基期为 {}–{}。总量增长倍数为（近期次数 + 1）÷（基期次数 + 1）。年均比按各自窗口年数折算，基期为零时留空。",start-o.tuning.baseline_years,start-1));
        notes.push("颠覆性得分 = 0.7 × 增长倍数 ÷（1 + 增长倍数）+ 0.3 × min(1, 5 × 中介中心性 + 2 × PageRank)。中心性未接入或未匹配时保留空值，网络贡献按零计入。".into());
    }
    for (key, label) in [
        ("result_gate", "阈值检查"),
        ("manual_review_gate", "人工复核"),
    ] {
        if full && let Some(op) = report.operations.get(key) {
            notes.push(format!(
                "{label}收到 {} 条记录，放行 {} 条。",
                op.input_count, op.output_count
            ));
        }
    }
    textflow_files::Report {
        title,
        summary: vec![
            ("文档", report.document_count.to_string()),
            ("保留词项", report.token_count.to_string()),
            (
                if report.routes.is_empty() {
                    "启用规则"
                } else {
                    "单路径最多启用规则"
                },
                report.enabled_rules.to_string(),
            ),
            ("分析耗时", format!("{:.1} ms", report.duration_ms)),
        ],
        notes,
        sheets: selected,
    }
}

pub fn export(report: &Report, dir: &Path) -> Result<Vec<PathBuf>> {
    export_with(report, dir, Formats::csv())
}
pub fn export_with(report: &Report, dir: &Path, formats: Formats) -> Result<Vec<PathBuf>> {
    export_cancellable(report, dir, formats, &crate::RunControl::default())
}

/// Monitor live headroom while staging. The report already occupies memory,
/// so its analysis estimate must not be charged again. A successful rename
/// is final, even if the OS reports less free RAM immediately afterwards.
fn guarded_export<T>(
    control: &crate::RunControl,
    schedule: Option<&crate::resources::Decision>,
    save: impl FnOnce(&crate::RunControl) -> Result<T>,
) -> Result<T> {
    let control = control.clone().guard_memory();
    control.start();
    control.check()?;
    // Analysis may have left its reduced pool before export began. Reuse
    // that decision for parallel renderers. Single-file JSON is sequential.
    let result = match schedule {
        Some(decision) => decision.run(|| save(&control)),
        None => save(&control),
    };
    if result.is_err() && control.is_stopping() {
        // Serializers may have wrapped the typed stop in an I/O error.
        return Err(crate::Stopped.into());
    }
    result
}

fn write_report_json(
    report: &Report,
    writer: impl Write,
    control: &crate::RunControl,
) -> Result<()> {
    struct Output<'a, W>(W, &'a crate::RunControl);
    impl<W: Write> Write for Output<'_, W> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.1.check().map_err(std::io::Error::other)?;
            self.0.write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0.flush()
        }
    }
    let mut output = BufWriter::with_capacity(65536, Output(writer, control));
    serde_json::to_writer(&mut output, report)?;
    output.flush()?;
    Ok(())
}

/// Save a single JSON report through the same checkpoints as a directory.
pub fn export_json_cancellable(
    report: &Report,
    path: &Path,
    control: &crate::RunControl,
) -> Result<()> {
    guarded_export(control, None, |control| {
        textflow_files::publish_file(path, |out| {
            write_report_json(report, out, control)?;
            control.publish()
        })
    })
}

pub fn export_cancellable(
    report: &Report,
    dir: &Path,
    formats: Formats,
    control: &crate::RunControl,
) -> Result<Vec<PathBuf>> {
    export_selected_cancellable(
        report,
        dir,
        ExportSelection {
            title: "语料分析报告",
            scope: QuickScope::Full,
            formats,
            json: true,
        },
        control,
    )
}
#[cfg(test)]
mod request_tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::fs;
    const REQUEST: &str = r#"{"documents":[{"doc_id":"1","raw_text":"城市变化"}],"rules":[{"kind":"stopwords","source":"变化"}]}"#;

    #[test]
    fn export_checks_the_current_reserve_and_honors_the_admitted_pool() -> Result<()> {
        use crate::{RunControl, resources};
        use textflow_kernels::runtime;
        let mut report = crate::analyze(serde_json::from_str(REQUEST)?)?;
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("output.json");
        let dir = temp.path().join("export");
        // An impossible reserve prevents both kinds of publication. If this
        // host has no telemetry, use an invalid setting to check propagation.
        let reserve = if resources::memory().is_some() {
            u64::MAX / resources::MIB
        } else {
            0
        };
        let blocked = RunControl::watched().with_memory_reserve_mib(Some(reserve));
        let table_error = export_cancellable(&report, &dir, Formats::csv(), &blocked).unwrap_err();
        let json_error = export_json_cancellable(&report, &file, &blocked).unwrap_err();
        assert!(table_error.to_string().contains("预留"));
        assert!(json_error.to_string().contains("预留"));
        assert_eq!(fs::read_dir(temp.path())?.count(), 0);

        let decision = report.resources.as_mut().unwrap();
        decision.mode = resources::Mode::Serial;
        decision.estimate.threads = 1;
        decision.estimated_bytes = u64::MAX;
        let fresh = || RunControl::watched().with_memory_reserve_mib(Some(1));
        guarded_export(&fresh(), Some(decision), |control| {
            assert_eq!(runtime::threads(), 1);
            assert_eq!(runtime::install(rayon::current_num_threads), 1);
            control.publish()
        })?;
        let files = fresh();
        export_cancellable(&report, &dir, Formats::csv(), &files)?;
        assert!(!files.request_stop());
        let single = fresh();
        export_json_cancellable(&report, &file, &single)?;
        assert!(!single.request_stop());
        assert_eq!(fs::read(&file)?, fs::read(dir.join("report.json"))?);
        Ok(())
    }

    #[test]
    fn a_stop_during_staging_preserves_its_type_and_discards_temporary_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let control = crate::RunControl::watched();
        let result: Result<()> = guarded_export(&control, None, |control| {
            textflow_files::publish(&temp.path().join("export"), |stage| {
                fs::write(stage.join("report.json"), b"partial")?;
                assert!(control.request_stop());
                anyhow::bail!("serializer failed")
            })
        });
        assert!(result.unwrap_err().is::<crate::Stopped>());
        assert_eq!(fs::read_dir(temp.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn streaming_preserves_buffered_prefix_including_split_utf8_and_exact_boundaries() -> Result<()>
    {
        let bytes = format!("\u{feff}{REQUEST}");
        let expected = serde_json::to_value(read_request(REQUEST.as_bytes())?)?;
        let plain = bytes.as_bytes();
        for limit in [
            3,
            bytes.find('城').unwrap() + 1,
            bytes.len() - 1,
            bytes.len(),
            bytes.len() + 1,
        ] {
            assert_eq!(
                serde_json::to_value(buffered_request(plain, limit)?)?,
                expected
            );
            assert!(buffered_request(format!("{bytes}0").as_bytes(), limit).is_err());
        }
        Ok(())
    }

    #[test]
    fn decoded_budget_covers_the_lazy_tail_and_all_gzip_members() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("multiple.json.gz");
        let json = REQUEST.replace("城市变化", &"城市变化".repeat(32_768));
        let bytes = json.as_bytes();
        let mut archive = Vec::new();
        for chunk in bytes.chunks(64 << 10) {
            let mut writer = GzEncoder::new(&mut archive, Compression::fast());
            writer.write_all(chunk)?;
            writer.finish()?;
        }
        assert!(archive.len() < bytes.len() / 4);
        fs::write(&file, archive)?;
        let mut budget = Budget {
            usable_bytes: Some(6 * bytes.len() as u64 - 1),
            ..Default::default()
        };
        for error in [
            load_with_budget(&file, budget).unwrap_err(),
            read_request_with_budget(bytes, budget).unwrap_err(),
            buffered_request(input::measured(bytes, budget), 1024).unwrap_err(),
        ] {
            assert!(format!("{error:#}").contains("内存预算不足"), "{error:#}");
        }
        budget.usable_bytes = Some(6 * bytes.len() as u64);
        let decoded = load_with_budget(&file, budget)?;
        assert_eq!(
            decoded.documents[0].raw_text.as_ref().unwrap().len(),
            "城市变化".len() * 32_768
        );
        Ok(())
    }

    #[test]
    fn gzip_round_trip_rejects_truncation_bad_crc_and_trailing_data() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("请求.JSON.GZ");
        let mut encoder = GzEncoder::new(vec![], Compression::fast());
        encoder.write_all(REQUEST.as_bytes())?;
        let mut archive = encoder.finish()?;
        fs::write(&file, &archive)?;
        assert_eq!(load(&file)?.rules[0].source, "变化");
        let n = archive.len();
        fs::write(&file, &archive[..n - 1])?;
        assert!(load(&file).is_err());
        archive[n - 8] ^= 1;
        fs::write(&file, &archive)?;
        assert!(load(&file).is_err());
        archive[n - 8] ^= 1;
        archive.extend(b"junk");
        fs::write(&file, &archive)?;
        assert!(load(&file).is_err());
        Ok(())
    }

    #[test]
    fn sparse_json_and_jsonl_keep_row_order_tail_keys_nulls_and_nested_fields() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let rows = [
            r#"{"id":"a","text":"first","k1":"keep"}"#,
            r#"{"id":"b","text":"second","none":null,"nested":{"tags":["x","y"]}}"#,
            r#"{"id":"c","text":"third","tail":"late"}"#,
        ];
        let json = temp.path().join("rows.json");
        fs::write(&json, format!("[{}]", rows.join(",")))?;
        let jsonl = temp.path().join("rows.jsonl");
        fs::write(&jsonl, format!("{}\n", rows.join("\n")))?;
        for path in [&json, &jsonl] {
            let q = load(path)?;
            assert_eq!(
                q.documents
                    .iter()
                    .map(|d| d.doc_id.as_str())
                    .collect::<Vec<_>>(),
                ["a", "b", "c"]
            );
            assert_eq!(q.documents[0].metadata, json!({"k1":"keep"}));
            let absent = q.documents[0].metadata.as_object().unwrap();
            assert!(!absent.contains_key("tail") && !absent.contains_key("none"));
            let meta = q.documents[1].metadata.as_object().unwrap();
            assert!(meta.contains_key("none") && meta["none"].is_null());
            assert_eq!(meta["nested"], json!({"tags":["x","y"]}));
            assert_eq!(q.documents[2].metadata, json!({"tail":"late"}));
            let mut docs = q.documents;
            let steps: Vec<crate::corpus::CorpusStep> = serde_json::from_value(json!([
                {"step":"filter_by_metadata","config":{"field":"nested.tags","operator":"contains","values_text":"y"}}
            ]))?;
            let mut tables = Tables::default();
            let mut trace = std::collections::BTreeMap::new();
            crate::corpus::apply(&steps, &mut docs, &mut tables, &mut trace, false)?;
            assert_eq!(
                docs.iter().map(|d| d.doc_id.as_str()).collect::<Vec<_>>(),
                ["b"]
            );
        }
        Ok(())
    }

    #[test]
    fn raw_inputs_keep_extra_metadata_and_never_repeat_the_long_text_column() -> Result<()> {
        let temp = tempfile::tempdir()?;
        for (name, body) in [
            (
                "docs.csv",
                "id,text,discipline,文献类型\nD1,城市交通,社会科学,论文\n",
            ),
            (
                "docs.json",
                r#"[{"id":"D1","text":"城市交通","discipline":"社会科学","文献类型":"论文"}]"#,
            ),
        ] {
            let path = temp.path().join(name);
            fs::write(&path, body)?;
            let q = load(&path)?;
            let meta = &q.documents[0].metadata;
            assert_eq!(meta["discipline"], "社会科学");
            assert_eq!(meta["文献类型"], "论文");
            assert!(meta.get("text").is_none());
        }
        Ok(())
    }

    #[test]
    fn structured_or_record_json_stays_unambiguous() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("data.json");
        fs::write(&path, format!("\u{feff}  {REQUEST}"))?;
        assert_eq!(
            load(&path)?.documents[0].raw_text.as_deref(),
            Some("城市变化")
        );
        for data in [r#"[{"text":"A"}]"#, r#"{"text":"A"}"#, r#"{"text":["A"]}"#] {
            fs::write(&path, data)?;
            assert_eq!(load(&path)?.documents[0].raw_text.as_deref(), Some("A"));
        }
        for data in [
            r#"{"documents":[],"documents":[]}"#,
            r#"{"documents":[],"text":"A"}"#,
            r#"{"stage":"broken","text":"valid record"}"#,
        ] {
            fs::write(&path, data)?;
            assert!(load(&path).is_err());
        }
        Ok(())
    }

    #[test]
    fn raw_json_input_reports_duplicates_in_both_budget_decoder_paths() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("data.json");
        for (data, detail) in [
            (
                r#"{"text":"first","text":"last"}"#,
                r#"重复字段 "text"（对象路径 $）"#,
            ),
            (
                r#"[{"text":"one"},{"text":"two","year":2021,"year":2023}]"#,
                r#"重复字段 "year"（对象路径 $[1]）"#,
            ),
        ] {
            fs::write(&path, data)?;
            for usable_bytes in [None, Some(6 * data.len() as u64)] {
                let budget = Budget {
                    usable_bytes,
                    ..Default::default()
                };
                let error = load_with_budget(&path, budget).unwrap_err();
                assert!(format!("{error:#}").contains(detail), "{error:#}");
            }
        }
        fs::write(
            &path,
            r#"{"documents":[{"doc_id":"1","raw_text":"one"}],"unexpected":true}"#,
        )?;
        let error = load(&path).unwrap_err();
        assert!(
            error.to_string().contains("unknown field `unexpected`"),
            "{error:#}"
        );
        Ok(())
    }
}
