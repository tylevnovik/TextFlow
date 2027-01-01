//! Only the small markup subset in our bundled manuals. Content is compiled into
//! the executable. No file access, shell calls, embedded HTML or external links.
use super::Page;
use std::{ops::Range, sync::OnceLock};

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub(super) enum Book {
    Start,
    Parameters,
    Engine,
    Compute,
    Limits,
    Migration,
    Keywords,
    Patterns,
    Plugins,
    Models,
    Semantic,
}

impl Book {
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "工作台",
            Self::Parameters => "节点参数",
            Self::Engine => "本机计算",
            Self::Compute => "命令行",
            Self::Limits => "适用范围",
            Self::Migration => "项目迁移",
            Self::Keywords => "关键词与术语提取",
            Self::Patterns => "正则规则",
            Self::Plugins => "Wasm 插件",
            Self::Models => "模型中心",
            Self::Semantic => "语义分析",
        }
    }
}

#[derive(Default, Debug)]
pub(super) struct Paragraph {
    pub label: String,
    pub text: String,
    pub code: bool,
}

pub(super) struct Chapter {
    pub book: Book,
    pub title: String,
    pub body: Vec<Paragraph>,
    pub copy: String,
    search: String,
}

fn plain(mut line: &str) -> String {
    let mut text = String::new();
    while let Some((prefix, tail)) = line.split_once("](") {
        let Some((before, label)) = prefix.rsplit_once('[') else {
            break;
        };
        let Some((_, rest)) = tail.split_once(')') else {
            break;
        };
        text.push_str(before);
        text.push_str(label);
        line = rest;
    }
    text.push_str(line);
    text.replace('`', "").replace("**", "")
}

fn parse(book: Book, source: &str) -> Vec<Chapter> {
    let mut chapters = vec![];
    let mut title = String::new();
    let mut body: Vec<Paragraph> = vec![];
    let mut lines = source.lines();
    let mut columns = vec![];
    while let Some(line) = lines.next() {
        let line = line.trim();
        if line.is_empty() {
            columns.clear();
            continue;
        }
        if line.starts_with('#') {
            if !body.is_empty() {
                chapters.push(Chapter::new(book, &title, std::mem::take(&mut body)));
            }
            title = plain(line.trim_start_matches('#').trim());
            continue;
        }
        if let Some(language) = line.strip_prefix("```") {
            let block = lines
                .by_ref()
                .take_while(|l| !l.trim().starts_with("```"))
                .collect::<Vec<_>>()
                .join("\n");
            body.push(Paragraph {
                code: true,
                label: language.to_ascii_uppercase(),
                text: block,
            });
            continue;
        }
        if line.starts_with('|') && line.ends_with('|') {
            let cells = line
                .trim_matches('|')
                .split('|')
                .map(|v| plain(v.trim()))
                .collect::<Vec<_>>();
            if columns.is_empty() {
                columns = cells;
                continue;
            }
            if cells.iter().all(|v| v.trim_matches(['-', ':']).is_empty()) {
                continue;
            }
            let text = cells
                .iter()
                .enumerate()
                .skip(1)
                .map(|(i, c)| {
                    if cells.len() > 2
                        && let Some(h) = columns.get(i)
                    {
                        format!("{h}  {c}")
                    } else {
                        c.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            body.push(Paragraph {
                label: cells[0].clone(),
                text,
                code: false,
            });
            continue;
        }
        let (label, text) = if let Some(text) = line.strip_prefix("- ") {
            ("•", text)
        } else if let Some((n, text)) = line.split_once(". ")
            && n.parse::<u16>().is_ok()
        {
            (n, text)
        } else {
            ("", line)
        };
        body.push(Paragraph {
            label: label.to_owned(),
            text: plain(text),
            code: false,
        });
    }
    if !body.is_empty() {
        chapters.push(Chapter::new(book, &title, body));
    }
    chapters
}

impl Chapter {
    fn new(book: Book, title: &str, body: Vec<Paragraph>) -> Self {
        let mut copy = title.to_owned();
        for part in &body {
            copy.push_str("\n\n");
            if !part.label.is_empty() && !part.code {
                copy.push_str(&part.label);
                copy.push_str("  ");
            }
            copy.push_str(&part.text);
        }
        Self {
            book,
            title: title.to_owned(),
            body,
            search: format!("{}\n{}", book.label(), copy.to_ascii_lowercase()),
            copy,
        }
    }
}

pub(super) fn chapters() -> &'static [Chapter] {
    static CHAPTERS: OnceLock<Vec<Chapter>> = OnceLock::new();
    CHAPTERS.get_or_init(|| {
        [
            (
                Book::Start,
                include_str!("../../../../docs/native-start.md"),
            ),
            (
                Book::Start,
                include_str!("../../../../docs/tutorial-samples.md"),
            ),
            (
                Book::Parameters,
                include_str!("../../../../docs/workflow-parameters.md"),
            ),
            (
                Book::Parameters,
                include_str!("../../../../docs/cluster-topics.md"),
            ),
            (
                Book::Start,
                include_str!("../../../../docs/first-analysis.md"),
            ),
            (
                Book::Parameters,
                include_str!("../../../../docs/word-analysis.md"),
            ),
            (
                Book::Semantic,
                include_str!("../../../../docs/model-review.md"),
            ),
            (
                Book::Engine,
                include_str!("../../../../docs/native-engine.md"),
            ),
            (Book::Engine, include_str!("../../../../docs/resources.md")),
            (
                Book::Migration,
                include_str!("../../../../docs/migration.md"),
            ),
            (Book::Keywords, include_str!("../../../../docs/yake.md")),
            (
                Book::Keywords,
                include_str!("../../../../docs/keywords-graph.md"),
            ),
            (
                Book::Keywords,
                include_str!("../../../../docs/keywords-terms.md"),
            ),
            (
                Book::Keywords,
                include_str!("../../../../docs/benchmark-keywords.md"),
            ),
            (Book::Patterns, include_str!("../../../../docs/regex.md")),
            (Book::Plugins, include_str!("../../../../docs/wasm.md")),
            (
                Book::Models,
                include_str!("../../../../docs/model-center.md"),
            ),
            (Book::Semantic, include_str!("../../../../docs/semantic.md")),
            (
                Book::Semantic,
                include_str!("../../../../docs/semantic-algorithms.md"),
            ),
            (
                Book::Semantic,
                include_str!("../../../../docs/cpu-inference.md"),
            ),
            (Book::Compute, include_str!("../../../../docs/compute.md")),
            (
                Book::Start,
                include_str!("../../../../docs/consumer-source.md"),
            ),
            (
                Book::Start,
                include_str!("../../../../docs/workshop-sources.md"),
            ),
            (
                Book::Start,
                include_str!("../../../../docs/reference-data.md"),
            ),
            (
                Book::Limits,
                include_str!("../../../../docs/current-status.md"),
            ),
        ]
        .into_iter()
        .flat_map(|(book, source)| parse(book, source))
        .collect()
    })
}

/// Match each node kind to an actual offline manual chapter. The association
/// belongs to the interface, never to the serialized project configuration.
pub(super) fn parameter_topic(kind: &str) -> &'static str {
    match kind {
        "corpus_input"
        | "deduplicate_documents"
        | "sample_corpus"
        | "split_corpus"
        | "select_documents"
        | "document_metadata"
        | "select_partition"
        | "filter_by_metadata"
        | "normalize_metadata"
        | "merge_corpora"
        | "bucket_by_time" => "语料范围与抽样",
        "clean_text" | "normalize_text" | "filter_terms" | "tokenize" => "清洗、切词和词表",
        "dictionary_input"
        | "apply_dictionary_rules"
        | "overlay_dictionary_rules"
        | "select_dictionary_tables" => "词表为什么没有命中",
        "frequency_statistics"
        | "term_document_analysis"
        | "term_year_analysis"
        | "cooccurrence_analysis" => "词频、词对和年份",
        "keyword_extraction" => "关键词与术语",
        "feature_term_selection" | "focus_terms" => "特征词与聚焦词项",
        "group_compare"
        | "keyness_analysis"
        | "institution_keyword_analysis"
        | "institution_topic_analysis" => "分组与机构对比",
        "similarity_analysis" => "用词项比较两篇文档",
        "cluster_evaluation" => "如何判断聚类分得好不好",
        "topic_modeling" => "主题建模、命名与代表文档",
        "document_clustering" | "keyword_clustering" => "分文档、分词，还是找主题",
        "build_network"
        | "graph_metrics"
        | "community_detection"
        | "link_prediction"
        | "main_path_analysis" => "网络与技术指标",
        "technology_indicators" | "technology_classification" => "观察增长时固定截止年份",
        "semantic_embedding" => "先决定模型看到什么",
        "semantic_neighbors" | "semantic_duplicates" | "semantic_search" | "semantic_rerank" => {
            "一次查找，分清三处数量"
        }
        "semantic_clusters"
        | "semantic_topics"
        | "semantic_projection"
        | "semantic_keywords"
        | "semantic_research" => "探索主题和候选短语",
        "semantic_sentiment" | "semantic_ner" | "semantic_stance" | "semantic_zero_shot" => {
            "让不确定的结果进入人工复核"
        }
        "join_results" | "manual_review_gate" | "result_gate" | "conditional_router" => {
            "连接结果与复核"
        }
        "save_wav" => "语音合成",
        "save_csv" | "save_xlsx" | "save_png" | "save_svg" | "save_html_report" => "五种输出",
        _ => "先做一组能核对的对照",
    }
}

pub(super) fn topic(page: Page, import: bool, evidence: bool, comparison: bool) -> &'static str {
    match page {
        Page::Projects => "项目、模板与备份",
        Page::Overview => "第一次做分析",
        Page::Corpus if import => "遇到乱码、说明行或多张表",
        Page::Corpus => "导入语料与构造正文",
        Page::Dictionary => "词表中心与规则命中",
        Page::Workflow => "看清工作流的来龙去脉",
        Page::Results if evidence => "从结果核对语境",
        Page::Results if comparison => "在一张表上核对差异",
        Page::Results => "读懂分析结果",
        Page::History => "运行记录与日志",
        Page::Reviews => "复核队列与写回",
        Page::Experiments => "对照实验与参数选择",
        Page::Models => "安装与管理本地模型",
        Page::Settings => "用哪一种模式",
    }
}

pub(super) fn results(words: &[String]) -> Vec<usize> {
    let mut matches = chapters()
        .iter()
        .enumerate()
        .filter(|(_, ch)| words.iter().all(|w| ch.search.contains(w)))
        .map(|(i, ch)| {
            let title = ch.title.to_ascii_lowercase();
            (words.iter().filter(|w| !title.contains(*w)).count(), i)
        })
        .collect::<Vec<_>>();
    matches.sort_unstable();
    let mut ranked = matches.into_iter().map(|(_, i)| i).collect::<Vec<_>>();
    if let Some(topic) = crate::coach::language::topic(&words.join(" "))
        && let Some(i) = chapters()
            .iter()
            .position(|ch| ch.title == topic.reference().0)
    {
        ranked.retain(|&id| id != i);
        ranked.insert(0, i);
    }
    ranked
}

#[test]
fn plain_requests_open_relevant_real_chapters_first() {
    for (topic, question) in crate::coach::language::cases() {
        let found = results(&[question.into()]);
        assert_eq!(
            found.first().map(|&i| chapters()[i].title.as_str()),
            Some(topic.reference().0),
            "{question}"
        );
    }
}

/// ASCII folding preserves UTF-8 byte offsets in the original Chinese text.
pub(super) fn highlights(text: &str, words: &[String]) -> Vec<Range<usize>> {
    if words.is_empty() {
        return vec![];
    }
    let lower = text.to_ascii_lowercase();
    let mut marks: Vec<_> = words
        .iter()
        .filter(|s| !s.is_empty())
        .flat_map(|s| lower.match_indices(s).map(|(i, w)| i..i + w.len()))
        .collect();
    marks.sort_unstable_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = vec![];
    for r in marks {
        if let Some(last) = merged.last_mut()
            && last.end >= r.start
        {
            last.end = last.end.max(r.end);
        } else {
            merged.push(r);
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_node_has_offline_help_that_survives_chapter_renames() {
        let catalog: serde_json::Value =
            serde_json::from_str(include_str!("../../../../resources/native-catalog.json"))
                .unwrap();
        let definitions = catalog["node_definitions"].as_array().unwrap();
        for name in definitions
            .iter()
            .map(|d| d["type"].as_str().unwrap())
            .chain([
                "semantic_embedding",
                "semantic_search",
                "semantic_ner",
                "semantic_topics",
            ])
        {
            let title = parameter_topic(name);
            assert!(
                chapters()
                    .iter()
                    .any(|ch| ch.book == Book::Parameters && ch.title == title),
                "missing parameter help for {name} ({title})"
            );
        }
    }
    #[test]
    fn every_context_has_exactly_one_landing_chapter() {
        for page in Page::ALL {
            for flags in 0..8 {
                let title = topic(page, flags & 1 != 0, flags & 2 != 0, flags & 4 != 0);
                assert_eq!(
                    chapters().iter().filter(|c| c.title == title).count(),
                    1,
                    "{title}"
                );
            }
        }
        for c in chapters() {
            assert!(!c.body.is_empty());
            for p in &c.body {
                assert!(!p.text.is_empty(), "{p:?}");
                if !p.code {
                    assert!(!p.text.contains("](") && !p.text.contains('`'), "{p:?}");
                }
            }
        }
    }
    #[test]
    fn coach_help_links_practice_files_to_terms_and_covers_every_step() {
        let hits = results(&["操作精灵".into(), "18 步".into()]);
        let lesson = &chapters()[hits[0]];
        assert_eq!(lesson.book, Book::Start);
        for (file, term) in [
            ("transport.csv", "轨道交通"),
            ("batteries.csv", "综合利用"),
            ("institutions.csv", "海绵城市"),
        ] {
            assert!(lesson.body.iter().any(|row| {
                row.text.contains(&format!("resources/coach/{file}")) && row.text.contains(term)
            }));
        }
        let steps = chapters()
            .iter()
            .skip(hits[0])
            .take_while(|ch| ch.title != "分析我自己的资料")
            .flat_map(|ch| &ch.body)
            .filter_map(|part| part.label.parse::<usize>().ok());
        assert!(steps.eq(1..=18));
        for query in ["f2", "带我去", "帮我做", "退出练习", "悬浮球"] {
            assert!(
                results(&[query.into()])
                    .iter()
                    .any(|i| chapters()[*i].book == Book::Start),
                "{query}"
            );
        }
    }

    #[test]
    fn orb_help_distinguishes_inspection_from_field_search() {
        let hits = results(&["悬浮球".into(), "shift+f1".into()]);
        let help = &chapters()[*hits.first().expect("offline orb help")];
        assert_eq!(help.book, Book::Start);
        assert_eq!(help.title, "悬浮球和点选解释");
        for term in ["拖动", "Esc", "输入框", "F2", "本机"] {
            assert!(help.copy.contains(term), "{term}");
        }
    }

    #[test]
    fn personal_workshops_and_form_finder_are_available_offline() {
        let start = |title: &str| {
            chapters()
                .iter()
                .find(|ch| ch.book == Book::Start && ch.title == title)
                .unwrap_or_else(|| panic!("missing chapter {title}"))
        };
        let personal = start("分析我自己的资料");
        let steps = personal
            .body
            .iter()
            .filter_map(|part| part.label.parse::<usize>().ok());
        assert!(steps.eq(1..=14));
        assert!(personal.copy.contains("我已核对正文"));
        assert!(personal.copy.contains("确认导入"));
        assert!(!personal.copy.contains("保留当前映射"));
        let workshops = start("八个进阶工坊");
        assert_eq!(
            workshops
                .body
                .iter()
                .filter(|p| !p.label.is_empty())
                .count(),
            8
        );
        assert!(start("换项目后继续练习").copy.contains("继续当前练习"));
        let proposal = start("用 F2 提问和预填参数");
        for phrase in [
            "请把最小词频设置为 3",
            "切词 生成 n-gram 设为 开启",
            "关键词提取 提取算法 设为 TextRank · 词语共现",
            "带我去",
            "帮我填入",
            "添加并编辑",
            "应用修改",
        ] {
            assert!(proposal.copy.contains(phrase), "{phrase}");
        }
        let finder = start("在表单里用 F2 定位字段");
        assert!(finder.copy.contains("ngram_max") && finder.copy.contains("生成 n-gram"));
    }

    #[test]
    fn native_extension_examples_are_searchable() {
        for (query, book) in [
            ("term-share.wasm", Book::Plugins),
            ("迁移旧项目", Book::Migration),
            ("keyword_method", Book::Keywords),
            ("multipartiterank", Book::Keywords),
            ("nc-value", Book::Keywords),
            ("inspec", Book::Keywords),
            ("系统预留", Book::Engine),
            ("--memory-reserve-mib", Book::Compute),
            ("mmr_lambda", Book::Semantic),
            ("embedrank", Book::Semantic),
            ("jaccard", Book::Compute),
            ("dice", Book::Compute),
            ("反向引用", Book::Patterns),
            ("bge-small-zh-v1.5-int8", Book::Models),
            ("语义分析", Book::Semantic),
        ] {
            assert!(
                results(&[query.into()])
                    .iter()
                    .any(|i| chapters()[*i].book == book),
                "{query}"
            );
        }
    }

    #[test]
    fn cpu_guide_keeps_engine_ids_and_precision_caveats_searchable() {
        let hits = results(&["specialized_q8".into(), "minilm".into()]);
        let chapter = hits
            .iter()
            .map(|i| &chapters()[*i])
            .find(|c| c.book == Book::Semantic && c.title == "怎样选择")
            .expect("CPU engine settings");
        let option = chapter
            .body
            .iter()
            .find(|p| p.text.contains("specialized_q8"))
            .expect("Q8 comparison row");
        assert!(option.label.contains("Q8"));
        assert!(option.text.contains("FP32") && option.text.contains("分类头"));
    }

    #[test]
    fn keyword_comparison_keeps_metric_units_and_model_free_methods() {
        let hits = results(&["c-value".into(), "f1@10".into()]);
        let c = &chapters()[*hits.first().expect("keyword benchmark chapter")];
        assert!(c.book == Book::Keywords);
        assert_eq!(c.title, "无模型方法的效果");
        let files = results(&["keywords-windows-x64.csv".into()]);
        assert_eq!(chapters()[files[0]].title, "中英文关键词评测");
        let row = c
            .body
            .iter()
            .find(|p| p.label == "C-Value")
            .expect("C-Value row");
        assert!(row.text.contains("中文 F1@10") && row.text.contains("英文 F1@10"));
        assert!(c.body.iter().any(|p| p.text.contains("百分比")));
    }

    #[test]
    fn independent_practice_is_findable_after_closing_the_orb() {
        let found = results(&["自己再做一次".into()]);
        let task = &chapters()[found[0]];
        assert_eq!(task.title, "自己再做一次");
        for clue in [
            "transport.csv",
            "补充映射",
            "乘客",
            "9 次",
            "6 篇",
            "221 行",
        ] {
            assert!(
                task.copy.contains(clue),
                "missing independent check: {clue}"
            );
        }
    }

    #[test]
    fn searches_body_and_title_with_merged_byte_ranges() {
        let found = results(&["乱码".into(), "gb18030".into()]);
        assert_eq!(
            chapters()[found[0]].title,
            topic(Page::Corpus, true, false, false)
        );
        assert!(results(&["非本文命令示例123456789".into()]).is_empty());
        let t = "引擎 Rust 原生原生";
        let h = highlights(t, &["原生".into(), "rust".into(), "生原".into()]);
        assert_eq!(
            h.into_iter().map(|r| &t[r]).collect::<Vec<_>>(),
            ["Rust", "原生原生"]
        );
    }
    #[test]
    fn formats_tables_and_links_but_preserves_code() {
        let docs = parse(
            Book::Compute,
            "# Heading\n## A\n| Key | B | C |\n|---|---|---|\n| `x` | [两字](a.md) | z |\n\n```json\n  {\"x\": \"`[a](b)\"}\n```\n",
        );
        let body = &docs[0].body;
        assert_eq!(body.len(), 2);
        assert_eq!(body[0].label, "x");
        assert_eq!(body[0].text, "B  两字\nC  z");
        assert!(body[1].code);
        assert_eq!(body[1].text, "  {\"x\": \"`[a](b)\"}");
    }
}
