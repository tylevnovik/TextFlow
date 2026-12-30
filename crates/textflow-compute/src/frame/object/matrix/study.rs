//! A single research measure, consuming an existing representation and
//! an explicit metadata table. Match by stable keys, never by line number.
use super::*;
use crate::semantic::semantic::{
    self, Document,
    research::{Metric, Options, Record},
};

pub(in crate::frame::object) fn metric(c: &Value) -> Result<Metric> {
    Metric::find(text(c, "study_metric")).context("请选择研究指标")
}

pub(in crate::frame::object) fn check(
    c: &Value,
    left: &Frame,
    right: Option<&Frame>,
) -> Result<(Metric, Options)> {
    let goal = metric(c)?;
    left.require("object_id")?;
    let t = right.context("请连接文档元数据表")?;
    let col = |k: &str| text(c, k);
    ensure!(
        matches!(col("match_policy"), "exact" | "intersection"),
        "请指定文档编号匹配范围"
    );
    t.require(col("id_field"))?;
    let mut options = Options::default();
    if goal.needs_year() {
        t.require(col("year_field"))?;
    }
    if goal.needs_kind() {
        t.require(col("kind_field"))?;
        options.kind_aliases = Options::parse_aliases(col("kind_aliases"))?;
    }
    if goal.history() && !col("title_field").is_empty() {
        t.require(col("title_field"))?;
    }
    if goal == Metric::Disciplines {
        t.require(col("discipline_field"))?;
    }
    if goal == Metric::Institutions {
        t.require(col("institution_field"))?;
    }
    if goal.needs_groups() || (goal.accepts_groups() && !col("research_group_field").is_empty()) {
        ensure!(
            !col("research_group_field").is_empty(),
            "这项研究需要已有组号。请先按编号连接成员表，再指定分组列。"
        );
        t.require(col("research_group_field"))?;
    }
    if goal.history() {
        options.prior_limit = integer(c, "prior_limit", 1, 100_000, "前序候选上限")?;
        if goal != Metric::Novelty {
            options.min_similarity = c["min_similarity"]
                .as_f64()
                .filter(|v| (-1.0..=1.0).contains(v))
                .context("相似度应在 −1 至 1 之间")? as f32;
        }
    }
    if goal.accepts_top_k() {
        options.top_k = integer(c, "top_k", 1, 128, "保留关联数")?;
    }
    options.validate()?;
    Ok((goal, options))
}

struct Entry<'a> {
    doc_id: &'a str,
    title: String,
    vector: Vec<f32>,
    kind: String,
    year: Option<i64>,
    group: Option<i64>,
    institution: String,
    discipline: String,
}
impl Entry<'_> {
    fn record(&self) -> Record<'_> {
        Record {
            doc: Document {
                id: self.doc_id,
                title: &self.title,
                vector: &self.vector,
                tokens: &[],
            },
            kind: &self.kind,
            year: self.year,
            group: self.group,
            institution: &self.institution,
            discipline: &self.discipline,
        }
    }
}

fn values(value: &Value) -> String {
    match value {
        Value::Array(list) => list
            .iter()
            .map(textflow_files::value_text)
            .collect::<Vec<_>>()
            .join(";"),
        _ => textflow_files::value_text(value),
    }
}

pub(super) fn run(c: &Value, t: &Frame, meta: &Frame, control: &RunControl) -> Result<Frame> {
    let (goal, options) = check(c, t, Some(meta))?;
    let data = handle(t)?;
    ensure!(
        data.unit == "document",
        "每行必须代表一篇文档。请检查矩阵单位，不能把词项、句子或段落当作文档。"
    );
    let mut metadata = HashMap::with_capacity(meta.rows.len());
    for (i, row) in meta.rows.iter().enumerate() {
        check_step(control, i)?;
        let key =
            id(&row[text(c, "id_field")]).with_context(|| format!("元数据第 {} 行", i + 1))?;
        if let Some(previous) = metadata.insert(key, i) {
            bail!(
                "元数据编号重复，见第 {} 行和第 {} 行。请先按文档汇总或去重。",
                previous + 1,
                i + 1
            );
        }
    }
    let mut entries = Vec::new();
    let mut positions = HashMap::new();
    let mut missing = 0;
    let mut zero = 0;
    let exact = c["match_policy"] == "exact";
    for (i, raw) in t.rows.iter().enumerate() {
        check_step(control, i)?;
        let doc_id = raw["object_id"].as_str().context("矩阵缺少对象编号")?;
        let Some(j) = metadata.remove(doc_id) else {
            ensure!(
                !exact,
                "矩阵第 {} 行编号「{}」没有对应的元数据。要只比较共有记录，请明确选择取交集。",
                i + 1,
                doc_id
            );
            missing += 1;
            continue;
        };
        let row = &data.vectors.rows[i];
        if row.is_empty() {
            zero += 1;
            continue;
        }
        ensure!(
            (entries.len() + 1).saturating_mul(data.vectors.width) <= MAX_CELLS,
            "研究需要展开稀疏向量，超过 400 万个数值。请先选取文档或减少特征。"
        );
        let mut vector = vec![0f32; data.vectors.width];
        for &(k, value) in row {
            vector[k] = value as f32;
        }
        let get = |key: &str| {
            let column = text(c, key);
            if column.is_empty() {
                String::new()
            } else {
                values(&meta.rows[j][column])
            }
        };
        let value = |key: &str, active: bool| if active { get(key) } else { String::new() };
        let year = value("year_field", goal.needs_year())
            .trim()
            .parse::<i64>()
            .ok();
        let group = value("research_group_field", goal.accepts_groups())
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|&g| g > 0);
        entries.push(Entry {
            doc_id,
            title: value("title_field", goal.history()),
            vector,
            year,
            group,
            kind: value("kind_field", goal.needs_kind()),
            discipline: value("discipline_field", goal == Metric::Disciplines),
            institution: value("institution_field", goal == Metric::Institutions),
        });
        ensure!(positions.insert(doc_id, (i, j)).is_none(), "矩阵编号重复");
    }
    ensure!(
        !exact || metadata.is_empty(),
        "元数据有 {} 个编号未在矩阵中找到。请核对编号或明确选择取交集。",
        metadata.len()
    );
    ensure!(
        !entries.is_empty(),
        "没有可用的文档向量。缺元数据 {missing} 篇，零向量 {zero} 篇，额外元数据 {} 篇。",
        metadata.len()
    );
    let inputs = entries.iter().map(Entry::record).collect::<Vec<_>>();
    let mut measured = semantic::with_host_budget(control.memory_budget()?.usable_bytes, || {
        goal.analyze(&inputs, &options, &|| control.check())
    })?;
    let result = measured.tables.remove(goal.key()).context("研究结果缺失")?;
    let mut out = Frame::new(
        goal.columns().iter().map(|s| s.to_string()).collect(),
        vec![],
    )?;
    for (i, row) in result.into_iter().enumerate() {
        check_step(control, i)?;
        let mut sources = Vec::new();
        for k in [
            "doc_id",
            "matched_doc_id",
            "source_doc_id",
            "target_doc_id",
            "source_doc_a",
            "source_doc_b",
            "paper_doc_id",
            "patent_doc_id",
        ] {
            if let Some(key) = row[k].as_str() {
                let &(a, b) = positions.get(key).context("研究结果的来源编号不在矩阵中")?;
                if !sources.contains(&Origin(0, a)) {
                    sources.extend([Origin(0, a), Origin(1, b)]);
                }
            }
        }
        out.push(row, sources)?;
    }
    out.audit = json!({"study_metric":goal.key(),"space_id":data.space,"dimensions":data.vectors.width,
        "documents":entries.len(),"origin_scope":if goal.history(){"linked_documents"}else{"representatives"},
        "exclusions":{"missing_metadata":missing,"zero_vector":zero,"metadata_only":metadata.len()},
        "match_policy":c["match_policy"],"empty_reason":measured.details["empty_reasons"][goal.key()],
        "study_details":measured.details});
    let title = crate::semantic::title(goal.key()).unwrap_or("研究指标");
    let origin = if goal.history() {
        "追溯到实际关联的文档。"
    } else {
        "行来源只列有代表性的文档，不代表分母中的全部文档。"
    };
    let note = format!(
        "{title}。矩阵与元数据按编号匹配，使用 {} 篇，缺元数据 {missing} 篇、仅有元数据 {} 篇、零向量 {zero} 篇。{origin}{}",
        entries.len(),
        metadata.len(),
        out.audit["empty_reason"].as_str().unwrap_or("")
    );
    out.audit["study_note"] = json!(note);
    Ok(out)
}
