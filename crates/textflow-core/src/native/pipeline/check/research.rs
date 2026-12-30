//! Show the configured study on the selected input before later filters.
//! The recorded run always reports actual post-filter coverage separately.
use super::Inspection;
use serde_json::{Value, json};
use textflow_compute::{
    research_field,
    semantic::{Research, semantic::research::Kind},
};

impl Inspection {
    pub(super) fn study_inputs(&self, docs: &[Value]) -> Vec<String> {
        let mut studies = Vec::new();
        for o in std::iter::once(&self.options)
            .chain(self.options.text_routes.iter().map(|r| &r.options))
        {
            for options in std::iter::once(o).chain(o.analysis_passes.iter().map(|a| &a.options)) {
                if let Some(study) = options.semantic.as_ref().and_then(|p| p.research.as_ref())
                    && !studies.contains(&study)
                {
                    studies.push(study);
                }
            }
        }
        studies
            .into_iter()
            .map(|study| coverage(study, docs.iter().filter(|d| self.selection.matches(d))))
            .collect()
    }
}

fn labelled(value: &str) -> bool {
    value
        .split([';', '；', '|', '\n'])
        .any(|s| !s.trim().is_empty())
}

fn coverage<'a>(study: &Research, rows: impl Iterator<Item = &'a Value>) -> String {
    let key = &study.kind_field;
    let (mut papers, mut patents, mut other, mut missing, mut excluded) = (0, 0, 0, 0, 0);
    let (mut years, mut institutions, mut disciplines, mut grouped) = (0, 0, 0, 0);
    let mut samples: Vec<(String, usize)> = Vec::new();
    for row in rows {
        // Select only the columns needed by the shared metadata reader.
        let mut projected = json!({});
        for name in [
            "year",
            "institution",
            key,
            &study.discipline_field,
            &study.group_field,
        ] {
            let head = name.split_once('.').map_or(name, |(head, _)| head);
            let head = if head == "id" { "doc_id" } else { head };
            if let Some(v) = row.get(head) {
                projected[head] = v.clone();
            } else if let Some(v) = row["extra_metadata"].get(name) {
                projected["extra_metadata"][name] = v.clone();
            }
        }
        let doc = super::super::input::document(projected, true, true);
        years += usize::from(doc.year.is_some_and(|y| (1..=9999).contains(&y)));
        institutions += usize::from(doc.institution.as_deref().is_some_and(labelled));
        disciplines += usize::from(labelled(&research_field(&doc, &study.discipline_field)));
        if !study.group_field.is_empty()
            && study
                .group_id(&research_field(&doc, &study.group_field))
                .is_some_and(|n| n > 0)
        {
            grouped += 1;
        }
        let raw = research_field(&doc, key);
        match study.options.resolve(&raw) {
            Kind::Paper => papers += 1,
            Kind::Patent => patents += 1,
            Kind::Other => {
                if raw.trim().is_empty() {
                    missing += 1;
                } else if study
                    .options
                    .kind_aliases
                    .contains_key(&raw.trim().to_ascii_lowercase())
                {
                    excluded += 1;
                    continue;
                } else if let Some((_, n)) = samples
                    .iter_mut()
                    .find(|(s, _)| s.eq_ignore_ascii_case(raw.trim()))
                {
                    *n += 1;
                } else if samples.len() < 3
                    && raw.len() <= 96
                    && !raw.chars().any(char::is_control)
                    && !matches!(key.as_str(), "title" | "raw_text")
                {
                    samples.push((raw.trim().to_owned(), 1));
                }
                other += 1;
            }
        }
    }
    let mut message = format!(
        "按「{key}」识别出论文 {papers} 篇、专利 {patents} 篇、未识别 {other} 篇（含空值 {missing} 篇）。自定义映射 {} 条，指定为其他 {excluded} 篇。",
        study.options.kind_aliases.len()
    );
    if !samples.is_empty() {
        message.push_str(&format!(
            "未识别的值包括 {}。",
            samples
                .into_iter()
                .map(|(s, n)| format!("「{s}」{n} 篇"))
                .collect::<Vec<_>>()
                .join("、")
        ));
    }
    if papers == 0 || patents == 0 {
        message.push_str("缺少一类材料，跨类型分析可能没有结果。请核对字段及取值。");
    }
    message.push_str(&format!(
        "\n有效年份 {years} 篇、机构 {institutions} 篇、学科「{}」{disciplines} 篇。",
        study.discipline_field
    ));
    if study.group_field.is_empty() {
        message.push_str(&format!("将独立拟合 {} 组。", study.options.cluster_k));
    } else {
        message.push_str(&format!(
            "沿用「{}」的正整数组号 {grouped} 篇，其余不分组。",
            study.group_field
        ));
    }
    message
}
