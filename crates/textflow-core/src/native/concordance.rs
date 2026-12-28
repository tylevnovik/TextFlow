//! Concordance for actual retained tokens. Raw text is displayed separately:
//! a canonical term can legitimately be absent from the original spelling.
mod excerpt;
#[cfg(test)]
mod keyword_tests;
mod phrases;
pub(crate) mod prefixes;
mod windows;
use super::store;
use crate::{
    model::{field, rows},
    repository::{self, ProjectSource},
};
use anyhow::{Context, Result, ensure};
use excerpt::SourceMarks;
pub use excerpt::{Excerpt, Spelling};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, fs, io::Read};
use textflow_compute::Document;
pub(crate) use windows::Basis;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Target {
    pub term: String,
    pub second: Option<String>,
    pub document: Option<String>,
}

impl Target {
    pub fn for_row(key: &str, row: &Value) -> Option<Self> {
        let (first, second, doc) = match textflow_compute::result_base(key) {
            "frequency_table" | "selected_feature_terms" | "keyword_cluster_result" => {
                ("term", None, false)
            }
            "term_document_table" | "semantic_keywords" => ("term", None, true),
            "keyword_result" => ("keyword", None, field(row, "scope") == "doc"),
            "cooccurrence_table" => (
                "term_a",
                Some(row.get("term_b")?.as_str()?.to_owned()),
                false,
            ),
            _ => return None,
        };
        let target = Self {
            term: row.get(first)?.as_str()?.to_owned(),
            second,
            document: if doc {
                Some(row.get("doc_id")?.as_str()?.to_owned())
            } else {
                None
            },
        };
        target.valid().then_some(target)
    }
    fn valid(&self) -> bool {
        !self.term.trim().is_empty()
            && self
                .second
                .as_ref()
                .is_none_or(|s| !s.trim().is_empty() && s != &self.term)
            && self.document.as_ref().is_none_or(|id| !id.is_empty())
    }
    pub fn label(&self) -> String {
        if let Some(b) = &self.second {
            format!("{}  ·  {}", self.term, b)
        } else {
            self.term.clone()
        }
    }
}
#[derive(Debug, Serialize)]
pub struct Concordance {
    #[serde(skip)]
    pub handle: String,
    pub target: Target,
    pub run_id: Option<String>,
    pub documents: Vec<Passage>,
    pub occurrences: usize,
    pub window: Option<usize>,
    pub focused: bool,
    pub result_key: String,
}

#[derive(Debug, Serialize)]
pub struct Passage {
    pub id: String,
    pub title: String,
    pub year: Option<i64>,
    pub source: String,
    pub original: String,
    pub tokens: Vec<String>,
    pub positions: Vec<usize>,
    /// Parallel to positions for keyword results. A protected token can
    /// render like several adjacent tokens, even within one document.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    widths: Vec<u8>,
    #[serde(skip)]
    marks: SourceMarks,
}

impl Passage {
    /// Exclusive token end for a hit starting at the given token offset.
    /// Co-occurrence windows still use the separate Concordance::window.
    pub fn hit_end(&self, at: usize) -> usize {
        let width = if self.widths.is_empty() {
            1
        } else {
            self.positions
                .binary_search(&at)
                .ok()
                .map_or(1, |i| usize::from(self.widths[i]))
        };
        at.saturating_add(width).min(self.tokens.len())
    }
}

pub(crate) fn collect<T, S>(
    target: Target,
    run_id: Option<String>,
    originals: Vec<Document>,
    basis: Basis,
    tokens: impl IntoIterator<Item = (S, T)>,
) -> Result<Concordance>
where
    S: AsRef<str>,
    T: AsRef<[String]> + Into<Vec<String>>,
{
    ensure!(target.valid(), "请先选中有效的词项");
    let mut raw = HashMap::with_capacity(originals.len());
    for mut doc in originals {
        let id = std::mem::take(&mut doc.doc_id);
        ensure!(
            !id.is_empty() && raw.insert(id, doc).is_none(),
            "正文快照的文档编号缺失或重复"
        );
    }
    let mut documents = vec![];
    let mut accepted = HashMap::<String, bool>::new();
    ensure!(
        basis.window.is_none() || target.second.is_some(),
        "窗口语境需要两个不同的词项"
    );
    let phrase = phrases::Keyword::for_target(&basis, &target);
    let mut occurrences = 0;
    for (id, row) in tokens {
        let id = id.as_ref();
        if target.document.as_deref().is_some_and(|only| id != only) {
            continue;
        }
        let (mut positions, widths) = if let Some(query) = &phrase {
            let source = raw.get(id).and_then(|doc| doc.raw_text.as_deref());
            query.hits(row.as_ref(), source.filter(|_| !basis.tokens_only))?
        } else {
            let mut first = false;
            let mut second = false;
            let mut positions = vec![];
            for (offset, term) in row.as_ref().iter().enumerate() {
                if term == &target.term {
                    first = true;
                } else if target.second.as_ref() == Some(term) {
                    second = true;
                } else {
                    continue;
                }
                positions.push(offset);
            }
            if !first || (target.second.is_some() && !second) {
                continue;
            }
            (positions, Vec::new())
        };
        if positions.is_empty() {
            continue;
        }
        let mut tokens: Vec<String> = row.into();
        if let Some(vocabulary) = &basis.focus {
            tokens.retain(|s| {
                if let Some(yes) = accepted.get(s) {
                    return *yes;
                }
                let yes = vocabulary.retains(s);
                accepted.insert(s.clone(), yes);
                yes
            });
            if basis.window.is_none() {
                positions = tokens
                    .iter()
                    .enumerate()
                    .filter_map(|(i, t)| (t == &target.term).then_some(i))
                    .collect();
            }
        }
        if let (Some(width), Some(b)) = (basis.window, target.second.as_deref()) {
            positions = windows::starts(&tokens, &target.term, b, width)
        }
        if positions.is_empty() {
            continue;
        }
        let doc = raw
            .remove(id)
            .context("分词结果与原文快照无法一一对应，请检查运行记录")?;
        occurrences += positions.len();
        documents.push(Passage {
            id: id.to_owned(),
            title: doc
                .title
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| id.to_owned()),
            year: doc.year,
            source: doc.source.unwrap_or_default(),
            original: doc.raw_text.context("原文快照没有保存正文")?,
            positions,
            widths,
            marks: Default::default(),
            tokens,
        });
    }
    documents.sort_unstable_by(|a, b| {
        b.positions
            .len()
            .cmp(&a.positions.len())
            .then_with(|| a.id.cmp(&b.id))
    });
    basis.verify(occurrences)?;
    // Do the source lookup once on the worker. Moving between hits or
    // drawing a frame only touches the bounded excerpt.
    let locate = |doc: &mut Passage| {
        doc.marks = match &phrase {
            Some(query) => SourceMarks::keyword(&doc.original, &doc.positions, query),
            None => SourceMarks::build(&doc.original, &doc.tokens, &target),
        }
    };
    if documents.len() >= 32 && textflow_kernels::runtime::threads() > 1 {
        use rayon::prelude::*;
        textflow_kernels::runtime::install(|| documents.par_iter_mut().for_each(locate))
    } else {
        documents.iter_mut().for_each(locate)
    }
    Ok(Concordance {
        window: basis.window,
        focused: basis.focus.is_some(),
        result_key: basis.key,
        handle: store::id("context"),
        target,
        run_id,
        documents,
        occurrences,
    })
}

#[derive(Deserialize)]
struct Words {
    doc_id: String,
    filtered_tokens: Vec<String>,
}

pub(crate) fn saved(source: &ProjectSource, p: &Value, target: Target) -> Result<Concordance> {
    let id = field(p, "run_id");
    ensure!(
        !id.is_empty() && source.matches(field(p, "project_id")),
        "当前项目或运行记录已变更"
    );
    let root = source.root();
    let project = repository::file(&store::child(root, "project.json")?)?;
    let run = rows(&project["run_history"])
        .iter()
        .find(|r| field(r, "run_id") == id && r["status"] == "completed")
        .context("找不到原运行记录")?;
    let key = field(p, "result_key");
    let stream = run["execution_plan"]["analysis_outputs"][key]["route"]
        .as_u64()
        .unwrap_or(1);
    let expected = textflow_compute::result_key("filtered_documents", usize::try_from(stream)?);
    let basis = Basis::archived(source, run, p)?;
    let dir = store::child(&store::child(root, "runs")?, id)?;
    let path = store::child(&dir, "corpus_snapshot.json")?;
    let originals: Vec<Document> =
        serde_json::from_slice(&fs::read(path).context("找不到原文快照，请检查运行目录")?)
            .context("无法读取原文快照")?;
    let mut words: Vec<Words> = windows::archive_table(source, run, &expected)?;
    prefixes::apply(&dir, &run["execution_plan"], key, &expected, &mut words)?;
    collect(
        target,
        Some(id.to_owned()),
        originals,
        basis,
        words.into_iter().map(|w| (w.doc_id, w.filtered_tokens)),
    )
}
// Export all matches without building a second in-memory table. The view owns
// the immutable data. A background worker can only upgrade its current handle.
impl Concordance {
    pub(crate) fn export(&self, source: &ProjectSource) -> Result<Value> {
        use std::io::Write;
        ensure!(!self.documents.is_empty(), "没有可导出的命中");
        let parent = store::directory(source.root(), "exports")?;
        let output = store::child(&parent, &store::id("语境"))?;
        let file_name = "语境.csv";
        textflow_files::publish(&output, |stage| {
            let mut file = fs::File::create_new(stage.join(file_name))?;
            file.write_all(&[0xef, 0xbb, 0xbf])?;
            let mut csv = csv::Writer::from_writer(file);
            csv.write_record([
                "来源",
                "文档编号",
                "标题",
                "年份",
                "数据源",
                "检索词",
                "同篇词",
                if self.window.is_some() {
                    "起始词序"
                } else {
                    "词序"
                },
                "前文",
                if self.window.is_some() {
                    "窗口词项"
                } else {
                    "命中"
                },
                "后文",
                "结果表",
                "是否聚焦",
                "窗口宽度",
                "结束词序",
                if matches!(
                    textflow_compute::result_base(&self.result_key),
                    "keyword_result" | "semantic_keywords"
                ) {
                    "命中词项 JSON"
                } else {
                    "窗口词项 JSON"
                },
            ])?;
            for doc in &self.documents {
                let year = doc.year.map(|v| v.to_string()).unwrap_or_default();
                for &i in &doc.positions {
                    let pre = doc.tokens[i.saturating_sub(8)..i].join(" ");
                    let end = self
                        .window
                        .map_or_else(|| doc.hit_end(i), |n| (i + n).min(doc.tokens.len()));
                    let post = doc.tokens[end..(end + 8).min(doc.tokens.len())].join(" ");
                    let hit = if self.window.is_none() && end > i + 1 {
                        self.target.term.clone()
                    } else {
                        doc.tokens[i..end].join(" ")
                    };
                    let width = self.window.map(|n| n.to_string()).unwrap_or_default();
                    let last = end.to_string();
                    let tokens = if self.window.is_some() || !doc.widths.is_empty() {
                        serde_json::to_string(&doc.tokens[i..end])?
                    } else {
                        String::new()
                    };
                    let index = (i + 1).to_string();
                    for value in [
                        self.run_id.as_deref().unwrap_or("快速统计"),
                        &doc.id,
                        &doc.title,
                        &year,
                        &doc.source,
                        &self.target.term,
                        self.target.second.as_deref().unwrap_or(""),
                        &index,
                        &pre,
                        &hit,
                        &post,
                        &self.result_key,
                        if self.focused { "是" } else { "否" },
                        &width,
                        &last,
                        &tokens,
                    ] {
                        csv.write_field(textflow_files::spreadsheet_text(value).as_bytes())?;
                    }
                    csv.write_record(None::<&[u8]>)?;
                }
            }
            csv.flush()?;
            Ok(())
        })?;
        Ok(
            serde_json::json!({"export_dir":output,"rows":self.occurrences,"files":[{"path":output.join(file_name),"format":"csv"}]}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn document(id: &str) -> Document {
        Document {
            doc_id: id.to_owned(),
            raw_text: Some("捷运 🚄 道路，城市\n交通与 RIVER。".into()),
            ..Default::default()
        }
    }
    #[test]
    fn retains_only_real_complete_tokens_and_exact_pairs() -> Result<()> {
        let pair = Target::for_row(
            "cooccurrence_table",
            &json!({"term_a":"轨道","term_b":"river"}),
        )
        .unwrap();
        let docs = vec![document("甲"), document("乙"), document("丙")];
        let data = [
            ("乙", vec!["轨道".into(), "river".into(), "轨道".into()]),
            ("甲", vec!["轨道交通".into(), "river".into()]),
        ];
        let result = collect(pair, None, docs, Basis::default(), data)?;
        assert_eq!(result.documents.len(), 1);
        assert_eq!(result.occurrences, 3);
        let doc = &result.documents[0];
        assert_eq!(doc.positions, [0, 1, 2]);
        assert_eq!(doc.id, "乙");
        assert_eq!(doc.snippet(0, None, 12).spelling, Spelling::Missing);
        let literal = doc.snippet(1, None, 14);
        assert_eq!(literal.spelling, Spelling::Literal);
        assert!(literal.text.contains("RIVER") && !literal.text.contains('\n'));
        assert!(Target::for_row("cooccurrence_table", &json!({"term_a":"a"})).is_none());
        assert!(Target::for_row("keyword_result", &json!({"keyword":"a","scope":"doc"})).is_none());
        assert!(
            Target::for_row("term_document_table", &json!({"term":"a","doc_id":"D1"})).is_some()
        );
        Ok(())
    }
}
