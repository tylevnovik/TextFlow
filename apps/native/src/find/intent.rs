//! Route common questions to an existing, inspectable command. Matching a
//! phrase never dispatches it or persists the search text.
use super::{Entry, Target};
use crate::coach::{Goal, Track, tasks::Task};

/// Split off just one requested value. Resolve it against the selected
/// parameter's actual type and options before showing any proposal.
pub(super) fn setting(text: &str) -> Option<(&str, &str)> {
    let separators = [
        "设置成",
        "设置为",
        "调整为",
        "调整到",
        "改为",
        "改成",
        "调到",
        "设成",
        "设为",
        "=",
        "＝",
    ];
    let (head, value) = separators.iter().find_map(|s| {
        text.trim()
            .trim_end_matches(['。', '？', '?'])
            .split_once(s)
    })?;
    let value = value.trim();
    let head = head.trim();
    if head.is_empty()
        || separators
            .iter()
            .any(|word| head.contains(word) || value.contains(word))
        || head.contains(['，', ',', '。'])
        || value.is_empty()
        || value.chars().count() > 80
    {
        return None;
    }
    Some((head, value))
}

/// A bare engine name points to the default. Keep qualified node fields,
/// runtime installation and actual-run diagnostics on their own paths.
pub(super) fn backend_setting(text: &str) -> bool {
    let compact = text
        .split_whitespace()
        .collect::<String>()
        .to_ascii_lowercase();
    let q = compact.trim_end_matches(['？', '?', '。', '啊', '呢', '吗']);
    let has = |words: &str| words.split_ascii_whitespace().any(|word| q.contains(word));
    if has(
        "命令行 cli textflowcompute 节点 加速包 安装 下载 实际 验证 生效 看出 怎么看 在跑 用上 命中 删除 取消 卸载",
    ) {
        return false;
    }
    let engines = "引擎 运算引擎 计算引擎 推理引擎 推理后端 计算后端 运算后端 gpu vulkan vulkangpu 显卡 rten 专用cpu directml specialized_gpu onnxruntime";
    engines.split_ascii_whitespace().any(|name| q == name)
        || (has(engines) && has("切换 换成 更换 选择 默认 设置 在哪 哪里 哪儿 如何 怎么 怎样"))
}

fn target(text: &str) -> Option<Target> {
    let lower = text.to_lowercase();
    let q = lower.as_str();
    let any = |phrases: &[&str]| phrases.iter().any(|s| q.contains(s));
    let parameter =
        |kind: &str, id: &str| Target::Coach(Goal::Parameter(kind.to_owned(), id.to_owned(), None));
    // Destructive or ambiguous requests require a specific catalog choice.
    if any(&[
        "删除",
        "清空",
        "不要导入",
        "取消",
        "覆盖",
        "卸载",
        "批量修改",
    ]) {
        return None;
    }
    if any(&[
        "最小词频",
        "最低词频",
        "词频下限",
        "词频门槛",
        "词频阈值",
        "min_term_frequency",
    ]) {
        return Some(parameter("filter_terms", "min_term_frequency"));
    }
    if any(&["共现窗口", "共现距离", "cooccurrence_window"]) {
        return Some(parameter("cooccurrence_analysis", "cooccurrence_window"));
    }
    if any(&["top_k_per_doc"])
        || (any(&["每篇", "单篇", "一篇"])
            && any(&["关键词", "关键字"])
            && any(&["几个", "保留", "数量", "最多", "提取多少"]))
    {
        return Some(parameter("keyword_extraction", "top_k_per_doc"));
    }
    if any(&[
        "自己的资料",
        "自己的数据",
        "我的数据",
        "我的资料",
        "我自己的文件",
        "用我的文件",
    ]) && !any(&["导出", "备份"])
    {
        return Some(Target::Course(Track::Personal));
    }
    if let Some(topic) = crate::coach::language::topic(q) {
        return Some(Target::Coach(topic.goal()));
    }
    let task = if backend_setting(q) {
        Task::InferenceBackend
    } else if (any(&["标题", "题名"])
        && any(&["摘要", "正文"])
        && any(&["正文", "合", "拼", "连接"]))
        || any(&[
            "字段映射",
            "拼接正文",
            "哪一列",
            "哪几列",
            "正文列",
            "多列合并",
        ])
    {
        Task::Mapping
    } else if any(&["乱码", "编码不对", "分隔符", "表头不对", "换工作表"]) {
        Task::ReaderOptions
    } else if any(&["对比", "比较", "差别", "差异", "看变化", "有什么不同"])
        && any(&["两次", "两轮", "上次", "两次运行", "前后", "跑了两次"])
    {
        Task::CompareRuns
    } else if any(&[
        "出现在哪",
        "哪几篇",
        "哪些文章",
        "来自哪",
        "在哪些文档",
        "词的出处",
        "查原文",
        "回到原文",
        "看原文",
        "上下文",
        "查语境",
    ]) {
        Task::Evidence
    } else if any(&[
        "不要拆",
        "不拆开",
        "别拆开",
        "不要切开",
        "不被拆",
        "保留短语",
        "分成一个词",
        "合成一个词",
        "作为一个词",
        "保持完整",
    ]) {
        Task::Phrases
    } else if any(&["停用词", "去掉无用词", "去掉常用词", "过滤常用词"]) {
        Task::Stopwords
    } else if any(&["保存到哪", "导出在哪", "导出到哪", "导出的文件", "导出位置"])
    {
        Task::RecentExport
    } else if any(&["导出", "保存为", "另存为"])
        && any(&[
            "表格", "图表", "结果", "excel", "报告", "html", "xlsx", "png", "csv",
        ])
    {
        Task::Export
    } else if any(&["导入", "导进", "打开", "读入", "上传"])
        && any(&[
            "文件", "数据", "文章", "语料", "excel", "文档", "csv", "txt", "json", "xlsx",
        ])
        && !any(&["项目包", "词表", "模型", "词典", "加速包"])
    {
        Task::ImportCorpus
    } else if any(&[
        "自动排",
        "整理",
        "排列",
        "排整齐",
        "摆整齐",
        "排一下",
        "太乱",
    ]) && any(&["画布", "节点", "工作流", "连线"])
    {
        Task::Arrange
    } else if any(&["接线", "连线", "连接起来", "连起来"])
        && any(&["节点", "怎么", "如何", "上游", "下游"])
    {
        Task::Link
    } else if any(&["验证", "校验", "检查"]) && any(&["流程", "工作流", "连线", "错误"])
    {
        Task::Check
    } else if any(&["运行", "执行", "跑一遍"])
        && any(&["工作流", "这个流程", "我的流程", "整个流程"])
    {
        Task::Run
    } else if any(&["快速统计", "快速看", "快速算", "先试算", "先算一下"])
        && !any(&["导出", "参数", "详情", "结束"])
    {
        Task::Quick
    } else if any(&["离线", "内置", "本机", "可用", "下载不到"]) && any(&["模型", "bge", "向量"])
    {
        Task::RefreshModels
    } else if any(&["深色", "浅色", "夜间模式", "暗黑模式", "换主题"]) {
        Task::Theme
    } else {
        return None;
    };
    Some(Target::Coach(Goal::Action(task)))
}

/// Prefer an exact label, except for the engine field shared by multiple
/// nodes. A bare query should locate the default when it is in scope.
pub(super) fn promote(entries: &[Entry], q: &str, mut found: Vec<usize>) -> Vec<usize> {
    let lower = q.to_lowercase();
    if lower != "推理引擎"
        && found
            .first()
            .is_some_and(|&i| entries[i].normalized == lower)
    {
        return found;
    }
    // Names such as “最小词频” can occur on more than one node. Explicitly
    // naming both the node and the field wins over a general intent match.
    if lower.contains(char::is_whitespace)
        && let Some(at) = found.iter().position(|&i| {
            let entry = &entries[i];
            let Target::Coach(Goal::Parameter(kind, key, _)) = &entry.target else {
                return false;
            };
            let qualified = |node: &str, field: &str| {
                lower.strip_prefix(node).is_some_and(|rest| {
                    rest.starts_with(char::is_whitespace) && rest.trim_start() == field
                })
            };
            qualified(&entry.hint.to_lowercase(), &entry.normalized)
                || qualified(&kind.to_lowercase(), &key.to_lowercase())
        })
    {
        found[..=at].rotate_right(1);
        return found;
    }
    if let Some(guess) = target(q)
        && let Some(index) = entries.iter().position(|entry| entry.target == guess)
    {
        found.retain(|&i| i != index);
        found.insert(0, index);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::{Entry, Goal, Target, Task, Track, promote, setting, target};
    #[test]
    fn beginner_queries_promote_the_intended_typed_action_over_other_candidates() {
        for (topic, question) in crate::coach::language::cases() {
            let wrong = Target::Coach(Goal::Action(Task::NewProject));
            let expected = Target::Coach(topic.goal());
            let entries = [wrong, expected.clone()]
                .map(|t| Entry::new(t, crate::Page::Corpus, "操作", "候选", "", ""));
            let ranked = promote(&entries, question, vec![0]);
            assert_eq!(entries[ranked[0]].target, expected, "{question}");
        }
    }
    #[test]
    fn questions_use_the_existing_catalog_and_require_specific_intents() {
        for (query, t) in [
            ("怎么把标题和摘要拼成正文？", Task::Mapping),
            ("Excel 文件怎么导进来", Task::ImportCorpus),
            ("这个词来自哪些文章", Task::Evidence),
            ("我想比较两次运行的差异", Task::CompareRuns),
            ("轨道交通不要拆开", Task::Phrases),
            ("整理一下画布上的连线", Task::Arrange),
            ("国内下载不到模型怎么办", Task::RefreshModels),
            ("上次导出的文件保存到哪了", Task::RecentExport),
        ] {
            assert_eq!(target(query), Some(Target::Coach(Goal::Action(t))));
        }
        assert_eq!(
            target("我想分析自己的数据"),
            Some(Target::Course(Track::Personal))
        );
        assert_eq!(target("要删除导出的文件吗"), None);
        assert_eq!(target("导入词表文件"), None);
        assert_eq!(target("取消导入预览"), None);
    }
    #[test]
    fn exact_title_and_current_tab_take_precedence() {
        let make = |t: Task| {
            Entry::new(
                Target::Coach(Goal::Action(t)),
                t.page(),
                "操作",
                t.title(),
                "",
                "",
            )
        };
        let list = [make(Task::Export), make(Task::RecentExport)];
        assert_eq!(promote(&list, "导出的文件在哪", vec![0, 1]), [1, 0]);
        assert_eq!(promote(&list, Task::Export.title(), vec![0, 1]), [0, 1]);
        assert!(promote(&list, "整理工作流画布", vec![]).is_empty());
    }
    #[test]
    fn a_qualified_parameter_beats_a_general_phrase() {
        use crate::Page;
        let row = |kind: &str, hint: &str| {
            Entry::new(
                Target::Coach(Goal::Parameter(
                    kind.into(),
                    "min_term_frequency".into(),
                    None,
                )),
                Page::Workflow,
                "改参数",
                "最小词频",
                hint,
                kind,
            )
        };
        let entries = [row("filter_terms", "过滤词条"), row("analysis", "分析")];
        for q in ["分析 最小词频", "analysis  min_term_frequency"] {
            assert_eq!(promote(&entries, q, vec![0, 1]), [1, 0]);
        }
        assert_eq!(promote(&entries, "如何设置最小词频", vec![1, 0]), [0, 1]);
    }
    #[test]
    fn assignments_have_exactly_one_field_and_a_value() {
        assert_eq!(setting("将最小词频调整为 3。"), Some(("将最小词频", "3")));
        assert_eq!(setting("过滤阈值=0.02"), Some(("过滤阈值", "0.02")));
        assert_eq!(
            setting("生成 n-gram 设为 开启"),
            Some(("生成 n-gram", "开启"))
        );
        assert_eq!(
            setting("关键词提取 提取算法 设为 TextRank · 词语共现"),
            Some(("关键词提取 提取算法", "TextRank · 词语共现"))
        );
        for text in [
            "设为3",
            "值=",
            "一次改为3并将另一个设为4",
            "参数1=2, 参数2=1",
            "另一个参数=2=3",
        ] {
            assert_eq!(setting(text), None);
        }
    }
}
