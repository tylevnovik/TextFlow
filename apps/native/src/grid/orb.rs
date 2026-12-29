//! Explain the hovered field using its rendered heading and original row ID.
//! Access individual cells directly so that packed result tables stay packed.
use super::{Page, Studio, Value, clip, display, results};

#[derive(Clone, Copy)]
enum Source<'a> {
    Corpus,
    Dictionary,
    Results(&'a str),
    Comparison(&'a str),
    History,
    Reviews,
    Experiments,
}

impl Studio {
    pub(crate) fn orb_column_explanation(
        &self,
        key: &str,
        row: Option<usize>,
    ) -> Option<(String, String)> {
        if self.grid.job.is_some() || row.is_some_and(|i| i >= self.record_count()) {
            return None;
        }
        let source = match self.page {
            Page::Corpus => Source::Corpus,
            Page::Dictionary => Source::Dictionary,
            Page::Results => {
                let table = textflow_core::result_base(&self.analysis.key);
                if self.analysis.comparison.is_some() {
                    Source::Comparison(table)
                } else {
                    Source::Results(table)
                }
            }
            Page::History if self.history.tab == 4 => Source::Results(""),
            Page::History => Source::History,
            Page::Reviews => Source::Reviews,
            Page::Experiments => Source::Experiments,
            _ => return None,
        };
        // Recomputing result_columns() could rescan a whole dynamic table.
        // The header already knows its exact caption, including compact labels.
        let columns = self.grid.orb_headings.borrow();
        let heading = columns
            .iter()
            .find(|(id, _, _)| id == key)
            .map_or_else(|| results::column_name(key), |(_, name, _)| name.as_str());
        Some(explain(source, key, heading, row, |i, k| self.cell(i, k)))
    }
}

fn short_value(key: &str, value: &Value) -> String {
    match value {
        Value::Null => "空白".into(),
        Value::String(v) if v.trim().is_empty() => "空白".into(),
        Value::String(v) if key == "status" => clip(results::status(v), 10),
        Value::String(v) => clip(v, 10).replace(['\n', '\r', '\t'], " "),
        Value::Array(items) if key == "variant_matrix" => format!("{} 组", items.len()),
        Value::Array(items) => format!("{} 项", items.len()),
        Value::Object(items) => format!("{} 个字段", items.len()),
        Value::Bool(flag) if key == "enabled" => if *flag { "启用" } else { "停用" }.into(),
        Value::Number(n) if key == "count_delta" && n.as_i64().is_some_and(|n| n > 0) => {
            format!("+{n}")
        }
        _ => display(value),
    }
}

fn explain<'a>(
    source: Source<'_>,
    key: &str,
    heading: &str,
    row: Option<usize>,
    read: impl Fn(usize, &str) -> &'a Value,
) -> (String, String) {
    let meaning = meaning(source, key);
    let Some(i) = row else {
        return (
            clip(heading, 15),
            format!("{meaning} 点击列名排序，再点一次反转顺序。"),
        );
    };
    let value = read(i, key);
    let title = clip(&format!("{heading} · {}", short_value(key, value)), 15);
    let body = match (source, key) {
        (Source::Corpus, "year")
            if value.as_i64().is_none()
                && !value
                    .as_str()
                    .is_some_and(|s| s.trim().parse::<i64>().is_ok()) =>
        {
            "这篇文档缺少年份或年份无法识别。双击文档核对年份，批量缺失时先检查导入的字段映射。"
                .into()
        }
        (Source::Comparison(_), "count_delta" | "count_change") => {
            match (
                read(i, "left_count").as_i64(),
                read(i, "right_count").as_i64(),
            ) {
                (Some(l), Some(r)) => format!(
                    "右表 {r} 减去左表 {l} 得到 {delta}。交换左右表可反向检查变化。",
                    delta = i128::from(r) - i128::from(l)
                ),
                (Some(_), None) => {
                    "只有左表有此项。右表没有对应记录，差值留空。选「仅左表」查看同类记录。".into()
                }
                (None, Some(_)) => {
                    "只有右表有此项。左表没有对应记录，差值留空。选「仅右表」查看同类记录。".into()
                }
                _ => meaning.into(),
            }
        }
        (Source::Results("frequency_table"), "tf" | "df" | "avg_per_doc")
        | (Source::Results("term_year_table"), "tf_in_year" | "df_in_year") => {
            let (tf, df, when) = if key.ends_with("_in_year") {
                ("tf_in_year", "df_in_year", "当年")
            } else {
                ("tf", "df", "")
            };
            match (
                read(i, "term").as_str(),
                read(i, tf).as_u64(),
                read(i, df).as_u64(),
            ) {
                (Some(term), Some(n), Some(d)) => format!(
                    "「{}」{when}共出现 {n} 次，分布在 {d} 篇文档中。{meaning}",
                    clip(term, 12)
                ),
                _ => meaning.into(),
            }
        }
        (Source::Results("frequency_table"), "coverage_ratio" | "documents_in_scope")
            if let (Some(n), Some(d)) = (
                read(i, "df").as_u64(),
                read(i, "documents_in_scope").as_u64(),
            ) && d > 0 =>
        {
            format!(
                "覆盖 {n}/{d} 篇文档，约 {:.2}%。{meaning}",
                n as f64 * 100. / d as f64
            )
        }
        (Source::Results("frequency_table"), "ratio" | "retained_tokens")
            if let (Some(n), Some(r)) = (read(i, "tf").as_u64(), read(i, "ratio").as_f64())
                && let Some(d) = textflow_core::model::retained_tokens(
                    n,
                    r,
                    read(i, "retained_tokens").as_u64(),
                ) =>
        {
            format!("保留词次占比为 {n}/{d}，约 {:.2}%。{meaning}", r * 100.)
        }
        (Source::Results("frequency_table"), "ratio")
        | (Source::Results("term_year_table"), "ratio_in_year") => {
            if let Some(n) = value.as_f64() {
                format!(
                    "换算成百分比约为 {}%。{meaning}",
                    display(&Value::from(n * 100.))
                )
            } else {
                meaning.into()
            }
        }
        _ => meaning.into(),
    };
    (title, body)
}

fn meaning(source: Source<'_>, key: &str) -> &'static str {
    use Source::*;
    match (source, key) {
        (Corpus, "title") => {
            "这篇文档在语料库中的名称。双击文档可对照正文，核对标题是否来自正确的源文件列。"
        }
        (Corpus, "year") => "导入或手填的文档年份。按年分析前先核对缺失值，双击文档可补填或修正。",
        (Corpus, "source") => {
            "记录这篇文档来自哪里。可在「语料范围」按常见来源筛选，核对不同来源的收录情况。"
        }
        (Corpus, "institution") => {
            "原始记录中的机构名称。做机构统计前，先检查同一机构是否有全称、简称等不同写法。"
        }
        (Dictionary, "source") => {
            "规则要查找的词或表达式。核对词表类别和启用状态，确认工作流实际使用了这类规则。"
        }
        (Dictionary, "target") => {
            "规则匹配后的目标写法。需要合并同义词时，把不同原词指向同一个规范名称。"
        }
        (Dictionary, "enabled") => {
            "这个开关针对单条规则。还要启用所在词表并运行相应处理节点，规则才有机会命中。"
        }
        (Dictionary, "last_hits") => {
            "上次运行中该规则的命中次数。多条路径可切换「命中来源」，修改词表后需重新运行。"
        }
        (Dictionary, "notes") => "记录这条规则的来源、理由或例外情况，便于复核时判断是否应该保留。",
        (Comparison(table), "left_count" | "right_count") => match table {
            "term_year_table" => {
                "这一侧同一词项在同一年的出现次数。空白表示该侧没有对应的词项和年份记录。"
            }
            "term_document_table" => {
                "这一侧同一词项在同一篇文档中的次数。两表按词项和文档编号对应，空白表示未匹配。"
            }
            "cooccurrence_table" => {
                "这一侧的词对共现次数。比较前核对两个分支的共现单位、窗口大小和保留门槛，空白表示该侧无记录。"
            }
            _ => "这一侧结果表中该词的总出现次数。空白表示该侧没有此项，可检查两个分支的筛选门槛。",
        },
        (Comparison(_), "count_delta") => {
            "右表计数减去左表计数。正数表示增加，负数表示减少，只有一侧有记录时留空。"
        }
        (Comparison(_), "count_change") => {
            "按左右两侧的计数判断增加、减少或相同。只在一侧有记录的项单列为「仅左表」或「仅右表」。"
        }
        (History, "started_at" | "timestamp") => {
            "运行或日志记录的时间。结合运行编号和阶段核对本次处理的先后顺序。"
        }
        (History, "workflow_name" | "variant_label") => {
            "这次运行使用的流程或实验方案。打开运行信息与参数快照可核对当时的实际设置。"
        }
        (History, "run_mode" | "cache_hit") => {
            "增量运行可复用符合条件的缓存。检查各节点的缓存命中情况，区分复用结果和重新计算。"
        }
        (History, "processed_document_count") => {
            "这次运行实际处理的文档数。工作流若设置抽样或输入范围，可能少于项目中的文档总数。"
        }
        (History, "duration_ms") => {
            "该节点在这次运行中记录的耗时，单位是毫秒。比较速度时也要检查输入规模和缓存命中。"
        }
        (History, "row_count" | "preview_rows") => {
            "行数是产物的总记录数，预览行数是预览范围。要查看完整产物，可打开后点「加载全部」。"
        }
        (History, "step" | "level" | "message") => {
            "运行日志中的阶段、级别或信息。双击该条日志查看完整内容，按发生时间查找异常原因。"
        }
        (History, _) => {
            "这是所选运行保存的记录。打开所选项核对当时的输入、执行状态或输出，便于追溯结果。"
        }
        (Reviews, _) => {
            "这是待核实的修改建议或其处理记录。打开建议查看依据，核对无误后再决定是否采纳。"
        }
        (Experiments, _) => {
            "这是保存的对照实验方案。打开方案核对各组参数，再结合运行记录比较同一流程的输出。"
        }
        (Results("wasm_table"), "share_percent") => {
            "示例插件已将占比换成百分数。分母是传入插件的词频之和，包括被插件最低词频门槛过滤的项。"
        }
        (Results("wasm_table"), _) => {
            "这是插件输出的字段。请结合插件说明、输入表和参数核对含义，双击一行查看完整记录。"
        }
        (Results("semantic_keywords"), "tf") => {
            "候选词在这篇文档中的出现次数。结合文档编号和相关性得分判断它能否代表该篇内容。"
        }
        (_, "term" | "keyword") => {
            "这一行统计或提取的词语。分词、短语保护和同义词归并都可能改变写法，可结合原文核对。"
        }
        (_, "tf") => "词频累计该词的每次出现。同一篇里出现三次，词频就增加三次。",
        (_, "df") => "文档频次统计有多少篇文档包含该词。同一篇里出现多次也只计一篇。",
        (_, "avg_per_doc") => "用词频除以文档频次，只对出现过这个词的文档求平均。",
        (_, "ratio" | "retained_tokens") => {
            "用该词的词频除以本次统计输入的词项总数。上游过滤或聚焦会改变分母，词频表门槛和显示筛选不会改变分母。"
        }
        (_, "coverage_ratio" | "documents_in_scope") => {
            "用含该词的文档数除以这条分支参与统计的文档总数。同一篇里出现多次仍只算一篇。"
        }
        (_, "year") => {
            "该记录对应的年份。比较年份时同时核对各年的文档量，避免把收录量的增长误读为热度变化。"
        }
        (_, "first_year" | "last_year") => {
            "该词在有年份记录的材料里最早或最晚出现的年份。日期缺失和收录范围都会影响边界。"
        }
        (_, "word_length") => {
            "这个词项包含的字符数。若结果里单字过多，可以检查工作流的词长过滤和单字保护设置。"
        }
        (_, "term_count_in_doc") => {
            "该词在本行文档中出现的次数。通过文档编号找到原文，可检查出现位置和具体语境。"
        }
        (_, "tf_in_year") => "把同一年内所有输入文档中该词的出现次数相加，一篇文档可以贡献多次。",
        (_, "df_in_year") => {
            "当年包含该词的文档篇数。每篇最多计一次，用来判断该词在这一年覆盖了多少文档。"
        }
        (_, "ratio_in_year") => {
            "该词当年的出现次数除以当年统计输入的词项总数。跨年比较时可同时查看年度文档数。"
        }
        (_, "term_a" | "term_b") => {
            "这两个词共同组成一对。结合共现窗口和原文判断联系，两个词靠近出现并不代表因果关系。"
        }
        (Results("cooccurrence_table"), "cooccurrence_count") => {
            "每个单位内同一词对最多计一次。滑窗或按句计数时，同一篇可计多次。按 Ctrl+E 逐次复核。"
        }
        (Results("cooccurrence_table"), "document_support") => {
            "至少一次共现的文档篇数。同一篇有多个命中，也只计一篇。"
        }
        (Results("cooccurrence_table"), "count_unit") => {
            "滑动窗口、句子或整篇文档。同一单位内的词对去重。"
        }
        (Results("cooccurrence_table"), "total_units") => {
            "覆盖全部非空单位，含只有一个词的短尾窗。筛选词对不改变总单位数。"
        }
        (Results("cooccurrence_table"), "unit_support_a" | "unit_support_b") => {
            "包含这个词的单位总数。两词各自的支持数用于计算 PMI、NPMI 和 LLR。"
        }
        (Results("cooccurrence_table"), "score" | "score_method") => {
            "PMI、NPMI 为负表示比独立预期更少同现。LLR 不区分方向。稀有词易得高分，建议同时看覆盖篇数。"
        }
        (
            Results("institution_keyword_cooccurrence" | "institution_topic_cooccurrence"),
            "contribution",
        ) => "按所选机构口径分配的贡献。均分时 2 家合著各得 0.5 篇，共现次数仍为实际关联篇数。",
        (Results("community_table"), "stability_ari") => {
            "不同随机种子下分区的两两调整兰德指数均值。1 表示一致，约 0 接近随机。只运行一次时为空。"
        }
        (Results("semantic_keywords"), "score") => {
            "候选词与文档的语义相关性。启用 MMR 时，还会考虑与已选词的重复程度，排名可能与这个分数不同。"
        }
        (_, "mmr_score") => {
            "选择关键词时综合相关性和重复程度的得分。已选入的近义词可能让相似候选词的得分降低。"
        }
        (_, "max_similarity") => {
            "这个候选词与已选词之间的最高相似度。值越高，表达的内容越可能和已有关键词重复。"
        }
        (_, "doc_id" | "unit_id") => {
            "标识参与分析的文档或文本单元。可用该编号追溯来源，排序后仍能识别同一条材料。"
        }
        (_, "raw_text" | "clean_text" | "normalized_text") => {
            "对应处理阶段的正文。按同一文档编号对照原文、清洗和标准化结果，可检查具体改动。"
        }
        (_, "tokens" | "filtered_tokens") => {
            "对应阶段的词项序列。对照分词和过滤后的记录，可检查短语是否拆开、哪些词被保留。"
        }
        (_, "score" | "similarity") => {
            "数值含义取决于本次使用的算法。请在同一方法和输入范围内比较，并回到原文核对。"
        }
        (_, "cluster_id" | "topic_id") => {
            "编号用于区分不同分组，大小没有优先顺序。结合代表词和组内文档判断各组的含义。"
        }
        (_, "rank") => {
            "生成结果时计算的排名。点击其他列重新排序只改变显示顺序，已保存的排名仍保留。"
        }
        (_, "selected") => {
            "该记录是否通过当前的筛选规则。导出结果也可能含未入选项，请同时核对排名和门槛。"
        }
        _ => "这是表中的一个字段。双击记录可核对完整内容，比较时注意使用相同的输入范围和处理设置。",
    }
}

#[cfg(test)]
mod tests {
    use super::{Source, explain};
    use crate::{Selection, Value, json};

    #[test]
    fn headers_use_the_rendered_caption_without_reading_records() {
        let (name, help) = explain(Source::Corpus, "title", "文档标题", None, |_, _| {
            panic!("header should not read any record")
        });
        assert_eq!(name, "文档标题");
        assert!(help.contains("列名排序"));
        let (_, help) = explain(
            Source::Dictionary,
            "source",
            "词条",
            None,
            |_, _| unreachable!(),
        );
        assert!(help.contains("规则"));
    }

    #[test]
    fn hovered_row_is_not_its_sorted_position_or_the_selected_row() {
        let records = [
            json!({"term":"甲","tf":7,"df":3}),
            json!({"term":"乙","tf":1,"df":1}),
            json!({"term":"丙","tf":31,"df":2}),
        ];
        let mut selection = Selection::default();
        selection.sort_by("tf");
        selection.rebuild(&records, "", &[], |r| r["term"] != "乙");
        assert_eq!(selection.visible, [2, 0]);
        selection.select_at(1);
        let (name, help) = explain(
            Source::Results("frequency_table"),
            "df",
            "文档频次",
            selection.visible.first().copied(),
            |i, k| {
                assert_eq!(i, 2);
                &records[i][k]
            },
        );
        assert_eq!(name, "文档频次 · 2");
        assert!(help.contains("丙") && help.contains("31 次") && help.contains("2 篇"));
        assert_eq!(selection.selected, Some(0));
    }

    fn detail(source: Source<'_>, key: &str, row: &Value) -> String {
        explain(source, key, key, Some(0), |_, k| &row[k]).1
    }

    #[test]
    fn percentages_refer_to_the_input_not_just_visible_rows() {
        let row = json!({"ratio":0.125,"ratio_in_year":0.025,"share_percent":12.5});
        let full = detail(Source::Results("frequency_table"), "ratio", &row);
        assert!(full.contains("12.5%") && full.contains("输入的词项总数"));
        let counts = json!({"tf":17,"df":13,"ratio":17./282.,"documents_in_scope":18});
        assert!(detail(Source::Results("frequency_table"), "ratio", &counts).contains("17/282"));
        assert!(
            detail(
                Source::Results("frequency_table"),
                "coverage_ratio",
                &counts
            )
            .contains("13/18")
        );
        let annual = detail(Source::Results("term_year_table"), "ratio_in_year", &row);
        assert!(annual.contains("2.5%") && annual.contains("当年"));
        let percent = detail(Source::Results("wasm_table"), "share_percent", &row);
        assert!(percent.contains("百分数") && !percent.contains("1250%"));
        assert!(detail(Source::Corpus, "year", &json!({"year":"不详"})).contains("字段映射"));
        assert!(!detail(Source::Corpus, "year", &json!({"year":"2022"})).contains("字段映射"));
    }

    #[test]
    fn compare_right_minus_left_and_distinguish_missing_from_zero() {
        let table = Source::Comparison("frequency_table");
        let both = json!({"left_count":9,"right_count":3,"count_delta":-6});
        assert!(detail(table, "count_delta", &both).contains("右表 3 减去左表 9 得到 -6"));
        for (row, side) in [
            (json!({"left_count":9}), "仅左表"),
            (json!({"right_count":3}), "仅右表"),
        ] {
            let help = detail(table, "count_delta", &row);
            assert!(help.contains(side) && help.contains("差值留空"));
        }
    }
}
