//! UTF-8 JSON is the lossless format. CSV output is spreadsheet-friendly,
//! including formula-leading text and multiline sources.
mod semantic;
use crate::{Document, Query, Report, Tables};
use anyhow::{Context, Result};
pub use semantic::semantic_notes;
use textflow_files::{Cell, Formats, Sheet};

use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
};

// A streaming JSON deserializer pulls individual bytes. Never send those
// directly to an inflater. Most requests fit in a small prefix and benefit
// from slice parsing. Beyond this budget keep the rest of the stream lazy.
pub fn read_request(input: impl Read) -> Result<Query> {
    buffered_request(input, 16 << 20)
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
        return read_request(flate2::bufread::MultiGzDecoder::new(input))
            .context("运行请求快照损坏");
    }
    let records = if ext == "json" {
        let bytes = fs::read(path).with_context(|| format!("无法读取 {}", path.display()))?;
        let data = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
        // Raw arrays and single unstructured records are also valid imports.
        // A typed request should not build an intermediate tree of all rules.
        let typed_error = if data.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{') {
            match serde_json::from_slice::<Query>(data) {
                Ok(query) => return Ok(query),
                Err(err) => Some(err),
            }
        } else {
            None
        };
        let parsed: Value = serde_json::from_slice(data)?;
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
    // The rank charts display ten values. Validate the order directly on
    // the typed input, without turning every pair into a JSON object twice
    // (once for HTML and once for PNG). Custom unsorted data still gets a
    // complete ranking. Project keywords take precedence over doc coverage.
    let top = |count: usize, sorted: bool| 0..if sorted { count.min(10) } else { count };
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
        notes.push(
            "词项分析按平滑 TF-IDF 计算词权重。“相似文档”表使用归一化稀疏词项向量的余弦相似度。"
                .into(),
        );
    }
    for run in report
        .operations
        .values()
        .filter(|run| run.details["keyword_method"] == "yake")
    {
        notes.push(format!("{}。由标题、过滤词项和关键词字段生成一至三个词的候选。文档分数为 1/(1+原始分)，项目分数按覆盖文档数加权。{} 篇因缺少候选改用过滤词频。",run.method,run.details["fallback_documents"]));
    }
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
pub fn export_cancellable(
    report: &Report,
    dir: &Path,
    formats: Formats,
    control: &crate::RunControl,
) -> Result<Vec<PathBuf>> {
    struct Output<'a>(File, &'a crate::RunControl);
    impl Write for Output<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.1.check().map_err(std::io::Error::other)?;
            self.0.write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0.flush()
        }
    }
    control.start();
    control.check()?;
    let result = textflow_files::publish(dir, |stage| {
        let check = || control.check();
        let mut view = analysis_report(report, "语料分析报告")?;
        for sheet in &mut view.sheets {
            sheet.set_checkpoint(&check);
        }
        let json = || -> Result<PathBuf> {
            let path = stage.join("report.json");
            let mut output =
                BufWriter::with_capacity(65536, Output(File::create_new(&path)?, control));
            serde_json::to_writer(&mut output, report)?;
            output.flush()?;
            Ok(path)
        };
        let render = || view.write(stage, formats);
        use textflow_kernels::runtime;
        let (tables, report_path) = if runtime::threads() > 1 {
            runtime::install(|| rayon::join(render, json))
        } else {
            (render(), json())
        };
        let mut files = tables?;
        files.push(report_path?);
        let destinations = files
            .into_iter()
            .map(|p| Ok(dir.join(p.strip_prefix(stage)?)))
            .collect::<Result<Vec<_>>>()?;
        control.publish()?;
        Ok(destinations)
    });
    control.check()?;
    result
}
#[cfg(test)]
mod request_tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    const REQUEST: &str = r#"{"documents":[{"doc_id":"1","raw_text":"城市变化"}],"rules":[{"kind":"stopwords","source":"变化"}]}"#;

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
