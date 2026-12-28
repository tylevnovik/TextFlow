//! UTF-8 JSON is the lossless format. CSV output is spreadsheet-friendly,
//! including formula-leading text and multiline sources.
mod input;
mod semantic;
use crate::{
    Document, Query, Report, Tables,
    resources::{self, Budget},
};
use anyhow::{Context, Result};
pub use input::JsonBudget;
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
    let records = if ext == "json" {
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
        let parsed: Value = guard.decode(data)?;
        if let Some(error) = typed_error
            && ["documents", "options", "stage"]
                .iter()
                .any(|key| parsed.get(key).is_some())
        {
            return Err(error.into());
        }
        textflow_files::from_json(parsed, usize::MAX)?
    } else {
        textflow_files::read(path, usize::MAX)?
    };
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
            let year = get(year)
                .map(|s| {
                    textflow_files::year(&Value::String(s))
                        .with_context(|| format!("第 {} 行年份无效", i + 2))
                })
                .transpose()?;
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
                raw_text: Some(raw_text),
                year,
                metadata,
                ..Default::default()
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Query {
        documents,
        ..Default::default()
    })
}

pub fn summarize(report: &Report) -> Value {
    json!({"engine":report.engine,"version":report.version,"input_sha256":report.input_sha256,
        "stage":report.stage,"options":report.options,"document_count":report.document_count,
        "resources":report.resources,
        "token_count":report.token_count,"enabled_rules":report.enabled_rules,"batches":report.batches,
        "parallelism":report.parallelism,"parallel_branches":report.parallel_branches,"clusters":report.clusters,"duration_ms":report.duration_ms})
}

/// Keep exported sheet names identical for live and historical results.
pub fn table_label(key: &str) -> &str {
    if let Some(title) = crate::semantic::title(key) {
        return title;
    }
    match key {
        "frequency_table" => "词频",
        "term_document_table" => "词与文档",
        "term_year_table" => "词与年份",
        "cooccurrence_table" => "词语共现",
        "similarity_table" => "相似文档",
        "selected_feature_terms" => "特征词",
        "keyword_result" => "关键词",
        "institution_keyword_cooccurrence" => "机构与关键词",
        "clustering_result" => "文档聚类",
        "keyword_cluster_result" => "关键词聚类",
        "topic_summary_table" => "主题概览",
        "institution_topic_cooccurrence" => "机构与主题",
        "audit_table" => "规则命中",
        "filtered_documents" => "过滤后词项",
        "group_compare_table" => "分组比较",
        "keyness_table" => "关键性分析",
        "cluster_evaluation_table" => "聚类评估",
        "time_bucket_assignments" => "时间分桶",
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

        _ => key,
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
        "keyword_result" => "关键词提取",
        "semantic_keywords" => title,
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
            score: Cell::number(r.score),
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
        sheets.push(Sheet::json(key, table_label(key), rows)?);
    }
    Ok(sheets)
}
/// Read recorded choices from both a live computation and an archived plan.
/// No model, corpus or current node defaults are needed to reissue a report.
pub fn lexical_notes<'a>(
    operations: impl IntoIterator<Item = (&'a str, &'a Value)>,
) -> Vec<String> {
    let mut notes = vec![];
    for (method, data) in operations {
        let branch = data["output_ordinal"]
            .as_u64()
            .filter(|&i| i > 1)
            .map_or_else(String::new, |i| format!(" · 输出 {i}"));
        if let Some(measure) = data["similarity_method"].as_str() {
            let metric = match measure {
                "cosine" => "比较 TF-IDF 向量方向。",
                "jaccard" => "交集词数除以并集词数。同一词项在每篇只计一次。",
                "dice" => "交集词数的两倍除以两篇词数之和。同一词项在每篇只计一次。",
                _ => continue,
            };
            notes.push(format!(
                "{method}{branch}。{metric}先按 {} 筛选，再保留最多 {} 对。",
                data["minimum"], data["limit"]
            ));
        }
        let Some(keyword_method) = data["keyword_method"].as_str() else {
            continue;
        };
        let mut summary = match data["project_scoring"].as_str() {
            Some("corpus") => "项目级按完整语料重新计算，保留文档边界，不受单篇截取数量影响。",
            Some("mean") => "项目级取各篇入选得分的平均值。",
            Some("maximum") => "项目级取各篇入选得分的最大值。",
            Some("documents") => "项目级按入选文档数计分。",
            _ => "项目级按各篇保留词的平均分和覆盖篇数加权汇总。",
        }
        .to_string();
        if let Some(n) = data["project_min_docs"].as_u64().filter(|&n| n > 1) {
            summary.push_str(&format!("项目词至少覆盖 {n} 篇文档。"));
        }
        if let Some(n) = data["keyword_min_chars"].as_u64().filter(|&n| n > 1) {
            summary.push_str(&format!("候选词至少含 {n} 个非空白字符。"));
        }
        if let Some(by_year) = data["institution_keyword_by_year"].as_bool() {
            let group = if by_year { "分年" } else { "跨年" };
            let min = data["institution_keyword_min_count"].as_u64().unwrap_or(1);
            summary.push_str(&format!("机构关键词{group}统计，至少关联 {min} 篇文档。"));
        }
        match keyword_method {
            "yake" => {
                let fields = data["source_fields"]
                    .as_array()
                    .map(|fields| {
                        fields
                            .iter()
                            .filter_map(|v| match v.as_str()? {
                                "title" => Some("标题"),
                                "filtered_tokens" => Some("过滤词项"),
                                "keyword_field" => Some("关键词字段"),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                            .join("、")
                    })
                    .unwrap_or_else(|| "标题、过滤词项、关键词字段".into());
                let max = data["max_ngram"].as_u64().unwrap_or(3);
                notes.push(format!("{method}{branch}。从{fields}生成最多含 {max} 个词的候选。文档分数为 1/(1+原始分)。{summary}{} 篇因缺少候选改用过滤词频。",data["fallback_documents"]));
            }
            "tfidf" => notes.push(format!(
                "{method}{branch}。按词频和逆文档频率计算关键词权重。{summary}"
            )),
            _ if data["project_scoring"].is_string() => {
                let mut note = format!(
                    "{method}{branch}。从过滤词项中提取，单篇得分为{}。{summary}有 {} 篇没有候选。",
                    data["score"].as_str().unwrap_or("算法分数"),
                    data["empty_documents"]
                );
                if let Some(checked) = data["boundaries"]["source_checked_documents"].as_u64() {
                    note.push_str(&format!(
                        "核对了 {checked} 篇的原文间隔，断开 {} 处。",
                        data["boundaries"]["gap_count"]
                    ));
                }
                notes.push(note);
            }
            _ => {}
        }
    }
    notes
}

pub fn analysis_report<'a>(
    report: &'a Report,
    title: &'a str,
) -> Result<textflow_files::Report<'a>> {
    let mut notes = vec![format!(
        "由 TextFlow Compute {} 生成。输入与参数的 SHA-256 摘要为 {}。",
        report.version, report.input_sha256
    )];
    let o = &report.options;
    notes.extend(semantic_notes(
        report
            .operations
            .iter()
            .map(|(key, op)| (key.as_str(), &op.details)),
    ));
    if report.batches.contains(&"tfidf") {
        notes.push("词项矩阵按平滑 TF-IDF 计算词权重。".into());
    }
    notes.extend(lexical_notes(
        report
            .operations
            .values()
            .map(|run| (run.method, &run.details)),
    ));
    for (label, cluster) in [
        ("文档", &report.clusters.documents),
        ("关键词", &report.clusters.terms),
    ] {
        if let Some(c) = cluster {
            notes.push(format!("{label}使用球面 K 均值聚类。计划 {} 组，实际 {} 组。跳过 {} 个零向量，执行 {} 轮，{}。",c.requested,c.groups,c.zero_rows,c.iterations,if c.converged{"已收敛"}else{"达到迭代上限"}));
        }
    }
    if o.document_clusters {
        notes.push(if o.cluster_evaluation {
            "文档散点图为二维投影。轮廓系数及 Davies–Bouldin 指数基于图中的二维欧氏距离，衡量该投影中的分离程度。"
        } else {"文档散点图使用二维投影，仅供探索。"}.into());
    }
    for (label, kind) in [
        ("主题模型", "topic_modeling"),
        ("机构主题", "institution_topic_analysis"),
    ] {
        if let Some(op) = report.operations.get(kind) {
            let m = &op.details;
            if let Some(algorithm) = m["algorithm"].as_str() {
                notes.push(format!("{label}基于 TF-IDF 矩阵，用 {} 提取 {} 个主题。保留 {} 个特征，迭代 {} 轮，{}。{}",
                    algorithm.to_uppercase(),m["groups"],m["features"],m["iterations"],if m["converged"]==true {"已收敛"} else {"达到迭代上限"},
                    if label=="机构主题" {"每篇文档按主导主题归入机构统计，主题编号仅对应本模型。"} else {"主题词按模型权重排序。"}));
            }
        }
    }
    if o.institution_topics && o.institution_topic_k.is_none() {
        notes.push("快速统计的机构主题根据文档簇汇总，使用各簇的代表词命名。".into());
    }
    if o.network
        .as_ref()
        .is_some_and(|n| n.main_path_mode.is_some())
    {
        notes.push(
            "主路径由词项共现网络推导，边方向受端点顺序影响。共现关系本身不能证明文献引证方向。"
                .into(),
        );
    }
    if let Some(tech) = &o.technology {
        notes.push(format!("技术指标以 {} 年为截止年，比较近三年和此前五年。分类依据预设阈值，仅用于筛选待核查的词项。",tech.indicator_current_year));
    }
    if let Some(c) = &o.keyness {
        notes.push(format!("关键性分析以「{}」为基准组，与「{}」比较。对数似然比 G² 衡量分布差异，方向请结合两组相对频率判断。",c.baseline_group,c.comparison_group));
    }
    for (key, label) in [
        ("result_gate", "阈值检查"),
        ("manual_review_gate", "人工复核"),
    ] {
        if let Some(op) = report.operations.get(key) {
            notes.push(format!(
                "{label}收到 {} 条记录，放行 {} 条。",
                op.input_count, op.output_count
            ));
        }
    }
    Ok(textflow_files::Report {
        title,
        summary: vec![
            ("文档", report.document_count.to_string()),
            ("保留词项", report.token_count.to_string()),
            ("启用规则", report.enabled_rules.to_string()),
            ("分析耗时", format!("{:.1} ms", report.duration_ms)),
        ],
        notes,
        sheets: sheets(&report.tables)?,
    })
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
    guarded_export(control, report.resources.as_ref(), |control| {
        textflow_files::publish(dir, |stage| {
            let check = || control.check();
            let mut view = analysis_report(report, "语料分析报告")?;
            for sheet in &mut view.sheets {
                sheet.set_checkpoint(&check);
            }
            let json = || -> Result<PathBuf> {
                let path = stage.join("report.json");
                write_report_json(report, File::create_new(&path)?, control)?;
                Ok(path)
            };
            let render = || -> Result<Vec<PathBuf>> {
                let (files, _) = view.write_scheduled(stage, formats, 320, None, &|| {
                    Ok(control.memory_budget()?.usable_bytes)
                })?;
                Ok(files.into_iter().map(|f| f.path).collect())
            };
            use textflow_kernels::runtime;
            let (tables, report_path) = runtime::install(|| {
                if runtime::threads() > 1
                    && report
                        .resources
                        .as_ref()
                        .is_none_or(|g| !g.estimate.sequential_branches)
                {
                    rayon::join(render, json)
                } else {
                    (render(), json())
                }
            });
            let mut files = tables?;
            files.push(report_path?);
            let destinations = files
                .into_iter()
                .map(|p| Ok(dir.join(p.strip_prefix(stage)?)))
                .collect::<Result<Vec<_>>>()?;
            control.publish()?;
            Ok(destinations)
        })
    })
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
}
