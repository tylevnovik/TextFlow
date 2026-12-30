//! Explain missing outputs from the rows actually considered by each measure.
//! No repeated nearest-neighbour search and no inference about real-world absence.
use super::{Data, Kind, Output};
use serde_json::{Value, json};

pub(super) fn explain(data: &Data<'_, '_>, out: &mut Output) {
    let details = &out.details;
    let mut reasons = json!({});
    let count = |section: &str, key: &str| details[section][key].as_u64().unwrap_or_default();
    let paper = count("history", "dated_papers");
    let patent = count("history", "dated_patents");
    let paper_pairs = count("history", "paper_candidates");
    let patent_pairs = count("history", "patent_candidates");
    let min = data.options.min_similarity;
    let limit = data.options.prior_limit;
    let base = |cross: bool| {
        let n = if cross { paper_pairs } else { patent_pairs };
        if patent == 0 || (cross && paper == 0) {
            return format!(
                "有有效年份的论文 {paper} 篇、专利 {patent} 件。请核对文献类型和年份字段。"
            );
        }
        if n == 0 {
            return if cross {
                "没有论文严格早于专利，同年不作先后判断。"
            } else {
                "没有年份不同的两件专利，同年不作先后判断。"
            }
            .to_owned();
        }
        let source = if cross {
            "早期论文"
        } else {
            "早期专利"
        };
        format!("每件专利最多检查{source} {limit} 条。本次比较 {n} 对，均未达到相似度 {min}。")
    };
    for (key, rows) in &out.tables {
        if !rows.is_empty() {
            continue;
        }
        let message = match key.as_str() {
            "research_novelty" => "没有可比较的文档。".into(),
            "research_transfer" => base(true),
            "research_routes" => base(false),
            "research_convergence" if out.tables["research_routes"].is_empty() => base(false),
            "research_convergence" => format!(
                "未找到同时关联两个不同组的早期专利的目标专利。前例须有正组号，且相似度均须达到 {min}。"
            ),
            "research_institutions" | "research_disciplines" => {
                let (id, name) = if key == "research_institutions" {
                    ("institutions", "机构")
                } else {
                    ("disciplines", "学科")
                };
                let names = count(id, "labels");
                let docs = count(id, "labelled_documents");
                let dropped = count(id, "excluded_zero_centers");
                format!(
                    "{docs} 篇记录有{name}标签。排除 {dropped} 个重心为零的标签后剩 {names} 个，至少需要 2 个。"
                )
            }
            "research_gaps" => {
                let a = count("coverage", "grouped_papers");
                let b = count("coverage", "grouped_patents");
                if a == 0 || b == 0 {
                    format!("已分组论文 {a} 篇、专利 {b} 件。两类都要有有效组号才能比较占比。")
                } else {
                    "没有分组的论文占比高于专利占比。仅列正差额。".into()
                }
            }
            "research_emerging" => {
                let n = count("trends", "grouped_and_dated");
                let missing = count("trends", "missing_prior_baseline");
                format!(
                    "{n} 篇记录同时有组号和年份。{missing} 个组别与年份组合缺少前三年基准，其余未见份额上升。"
                )
            }
            "research_drift" => format!(
                "需要至少两个不同观测年份有可用重心。已排除 {} 个零重心。",
                count("trends", "excluded_zero_centers")
            ),
            _ => continue,
        };
        reasons[key] = Value::String(message);
    }
    let mut missing = 0;
    let mut unrecognized = 0;
    let mut explicitly_other = 0;
    for (r, kind) in data.records.iter().zip(&data.kinds) {
        if *kind == Kind::Other {
            if r.kind.trim().is_empty() {
                missing += 1
            } else if data
                .options
                .kind_aliases
                .contains_key(&r.kind.trim().to_ascii_lowercase())
            {
                explicitly_other += 1
            } else {
                unrecognized += 1
            }
        }
    }
    out.details["types"] =
        json!({"missing":missing,"unrecognized":unrecognized,"explicit_other":explicitly_other});
    out.details["empty_reasons"] = reasons;
}
