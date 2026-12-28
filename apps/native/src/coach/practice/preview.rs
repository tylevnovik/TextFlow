//! Port descriptions for the current lesson. Use the imported records and
//! the chosen dictionary. Counts of matches only belong in a completed run.
use super::{PracticeOp, Studio, Value, field, lexicon};

impl Studio {
    pub(crate) fn practice_node_preview(&self, kind: &str) -> Option<(String, String)> {
        let course = self.coach.active_course()?;
        let PracticeOp::Add(active) = self.coach.practice.dialog.as_ref()? else {
            return None;
        };
        if *active != kind || !self.coach_imported(course) {
            return None;
        }
        preview(kind, course, &self.ws.corpus)
    }
}

fn preview(kind: &str, course: usize, docs: &[Value]) -> Option<(String, String)> {
    let doc = docs.first()?;
    let title = field(doc, "title");
    let id = field(doc, "doc_id");
    let count = docs.len();
    let phrase = lexicon::phrase(course);
    let table = lexicon::table_name(course);
    let result = ["词频表", "词语共现表", "机构关键词表"].get(course)?;
    Some(match kind {
        "corpus_input" => (
            format!("刚导入的 {count} 篇文档"),
            format!("全部 {count} 篇，保留年份和机构"),
        ),
        "dictionary_input" => (
            format!("项目中的「{table}」"),
            format!("短语「{phrase}」和其他启用的规则"),
        ),
        "clean_text" => (
            format!("{count} 篇文档的标题和摘要"),
            "去掉网址和多余空格的正文".into(),
        ),
        "normalize_text" => (
            format!("{count} 篇清洗过的正文"),
            "保留原文中的数字和日期写法".into(),
        ),
        "tokenize" => (
            format!("{id} · {title}"),
            format!("「{phrase}」作为一个词保留"),
        ),
        "apply_dictionary_rules" => (
            format!("切出的词和「{table}」"),
            "处理后的词和命中的规则".into(),
        ),
        "filter_terms" => (
            format!("{count} 篇文档中切出的词"),
            format!("符合条件的词，如「{phrase}」"),
        ),
        "frequency_statistics" if course == 0 => (
            format!("「{phrase}」等词"),
            "每个词的出现次数和文档数".into(),
        ),
        "cooccurrence_analysis" if course == 1 => (
            format!("「电池」「{phrase}」等词"),
            "每对词在同一窗口内出现的次数".into(),
        ),
        "keyword_extraction" if course == 2 => {
            (format!("{id} · {title}"), "各篇文章的关键词和权重".into())
        }
        "institution_keyword_analysis" if course == 2 => (
            format!("{}等机构的关键词", field(doc, "institution")),
            "按机构和年份统计的文档数".into(),
        ),
        "save_csv" => ((*result).into(), "可以用 Excel 打开的 CSV 文件".into()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn examples_use_imported_records_and_never_predict_run_counts() {
        let docs = [json!({"doc_id":"R02", "title":"花园", "institution":"海棠城市学院"})];
        let (input, output) = preview("corpus_input", 2, &docs).unwrap();
        assert!(input.contains("1 篇") && output.contains("1 篇"));
        assert_eq!(preview("tokenize", 2, &docs).unwrap().0, "R02 · 花园");
        assert!(
            preview("institution_keyword_analysis", 2, &docs)
                .unwrap()
                .0
                .contains("海棠城市学院")
        );
        for (c, word) in ["轨道交通", "液冷板", "雨水花园"].iter().enumerate() {
            assert!(preview("tokenize", c, &docs).unwrap().1.contains(word));
            assert!(
                preview("dictionary_input", c, &docs)
                    .unwrap()
                    .1
                    .contains(word)
            );
            assert!(preview("save_csv", c, &docs).is_some());
        }
        assert!(preview("frequency_statistics", 1, &docs).is_none());
        assert!(preview("tokenize", 3, &docs).is_none());
        assert!(preview("corpus_input", 0, &[]).is_none());
    }
}
