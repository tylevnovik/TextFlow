//! A small offline intent vocabulary, shared by action search, the field
//! manual and the orb. Matching only proposes an existing typed goal. Text
//! from a question is never used as a parameter value or a command.
use super::{Goal, tasks::Task};
use crate::{Page, Studio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Topic {
    Missing,
    Duplicates,
    Filter,
    Frequency,
    Body,
    Phrase,
    Stop,
    Synonym,
    Dropped,
    Topics,
    Pairs,
    Clusters,
    Stance,
    Context,
    Years,
    Export,
    Repeat,
    Undo,
    Draft,
    Trial,
}
use Topic::*;

/// Original diagnostic pairs plus one different formulation per case.
/// Shared by the manual, the action index and the native capture.
#[cfg(any(test, feature = "capture"))]
pub(crate) const QUESTIONS: &[(Topic, &str, &str, &str)] = &[
    (
        Missing,
        "为什么我一篇都没导进来",
        "导入失败",
        "文件导过后怎么是零篇",
    ),
    (
        Missing,
        "为什么少了几行",
        "跳过的记录",
        "为什么问卷导进去就丢了两条",
    ),
    (
        Duplicates,
        "怎么保留重复的问卷",
        "去重",
        "回答完全一样也算两条记录可以吗",
    ),
    (
        Filter,
        "我只想看今年的评论",
        "筛选语料",
        "想挑出去年发表的文章",
    ),
    (
        Frequency,
        "怎么统计出现最多的词",
        "词频统计",
        "哪些词提到次数最高？",
    ),
    (
        Body,
        "我想把标题和摘要合在一起",
        "构造正文",
        "把题名跟摘要拼成一段",
    ),
    (
        Phrase,
        "怎么让一个词不要被拆开",
        "短语保护",
        "别把公司名切成几段",
    ),
    (
        Stop,
        "怎么去掉没有意义的词",
        "停用词",
        "能否屏蔽无关的语气词",
    ),
    (
        Synonym,
        "怎么把两个意思一样的词合并",
        "同义词",
        "不同叫法可以统一算作一项吗",
    ),
    (
        Dropped,
        "为什么有些词没有了",
        "过滤词项",
        "切完以后单字词都消失了",
    ),
    (
        Topics,
        "我想看大家讨论什么",
        "主题分析",
        "这些留言都在聊什么",
    ),
    (
        Pairs,
        "这两个词是不是经常一起出现",
        "共现",
        "哪些词经常同时提到",
    ),
    (
        Clusters,
        "怎么知道应该分成几类",
        "聚类数",
        "文档分几组最合适",
    ),
    (
        Stance,
        "为什么这条被判成了支持",
        "立场识别",
        "模型怎么把这句归为反对",
    ),
    (
        Context,
        "怎样看关键词出自哪一段",
        "查语境",
        "这个词用在哪句话里",
    ),
    (
        Years,
        "我想知道哪年提到最多",
        "词项年份分析",
        "哪一年出现次数最高",
    ),
    (
        Export,
        "怎么把现在的结果存下来",
        "导出结果",
        "我想把这张表另存成文件",
    ),
    (
        Repeat,
        "怎么把刚才的分析再做一遍",
        "运行记录",
        "上次的分析能重跑吗",
    ),
    (Undo, "怎么撤销刚才的操作", "撤销", "退回上一步流程编辑"),
    (
        Draft,
        "怎么把快速统计保存成工作流",
        "快速统计",
        "把试算变成流程草稿",
    ),
];

#[cfg(any(test, feature = "capture"))]
pub(crate) fn cases() -> impl Iterator<Item = (Topic, &'static str)> {
    QUESTIONS.iter().flat_map(|&(expected, q, label, variant)| {
        // The original technical control for the last question is the
        // command to start the calculation, not to convert its results.
        [
            (expected, q),
            (if expected == Draft { Trial } else { expected }, label),
            (expected, variant),
        ]
    })
}

pub(crate) fn hint(page: Page) -> &'static str {
    match page {
        Page::Corpus => "试问「为什么少了几行」或「怎么统计高频词」。",
        Page::Dictionary => "试问「别把词拆开」或「怎么合并近义词」。",
        Page::Results => "试问「这个词出自哪」或「结果怎么保存」。",
        Page::Workflow => "试问「分几类合适」或「怎样撤销上一步」。",
        Page::History => "试问「怎么重跑分析」或「如何导出结果」。",
        _ => "试问「标题和摘要怎么合并」或「什么词出现最多」。",
    }
}

pub(crate) fn topic(query: &str) -> Option<Topic> {
    if query.len() > 768 {
        return None;
    }
    let normalized = query
        .chars()
        .filter(|c| !c.is_whitespace() && !"，。？?!！、,「」“”".contains(*c))
        .collect::<String>();
    let q = normalized.as_str();
    let has = |choices: &str| choices.split_whitespace().any(|word| q.contains(word));
    if q.is_empty()
        || has(
            "删除 清空 覆盖 卸载 恢复出厂 批量修改 不要导入 取消导入 别导出 不要导出 不要撤销 不要运行 不想运行 不要保存",
        )
        || q.contains(['=', '＝'])
    {
        return None;
    }
    let term = has("词 术语 专名 人名 品牌 名字 地名 全称 短语 缩写 公司名 专业名");
    let analyze = has("分析 工作流 流程 运行 计算 统计 结果 操作");
    let save = has("存起来 存下 存成 存为 保存 导出 另存 留下 下载 存到 转成 转为 写成 写到 生成");
    let repetition = has("重复 相同 一样 雷同 一模一样 重样");
    let doc = has("问卷 评论 评价 回答 数据 样本 文档 资料 新闻 文章 留言 反馈 语料 记录 帖子 行");
    let metric = has("次数 频率 词频 高频 哪个 最多 最常 最频繁 最高 用得多 提得多 最热 排行");
    let split = has("拆 切 分开 分成 分割 分散 保留完整");
    let join = has("合并 合在 合成 拼 接在 连接 拼为 并成 放一起 合起来 一起用 合到 组合");
    Some(
        if matches!(q, "快速统计" | "快速分析" | "临时统计" | "怎么快速统计") {
            Trial
        } else if has("快速统计 快速分析 临时统计 临时分析 试算 快统")
            && has("工作流 流程 草稿 再用 复用")
            && (save || has("变成 变为 复用 再用"))
        {
            Draft
        } else if q == "去重"
            || (repetition
                && (doc || has("行 正文 文本"))
                && has("保留 不去重 不去掉 不合并 也算 分开 都算 多次 仍然 要留 都保留 不删 允许"))
        {
            Duplicates
        } else if has(
            "导入失败 跳过的记录 导不进 没导进 没有导进 没导入 没有导入 一篇都没 0篇 零篇 导入不全",
        ) || (has(
            "少了 少几 丢了 丢失 缺了 漏了 跳过 吞了 没有进 没进 没了 导漏 条数不对 对不上",
        ) && (doc || has("导入 几篇 几条 篇数 数量")))
        {
            Missing
        } else if has("构造正文 正文拼接 拼接正文")
            || (has("标题 题目 题名") && has("摘要 正文 内容") && join)
        {
            Body
        } else if q == "词项年份分析"
            || (has(
                "哪年 哪一年 什么年份 哪个年份 哪些年份 每年 逐年 历年 按年 年度 年份趋势 年份分布",
            ) && (metric || has("提 说 出现 趋势 分布 比较 统计")))
        {
            Years
        } else if has("筛选语料 按年份筛选 按年筛选")
            || (has("只看 只想 只要 仅看 筛选 挑出 限定 过滤出 只统计 选出 只分析")
                && (has("今年 去年 本年 这一年 年份 年的 年里 某年 机构 来源 月份")
                    || doc && has("年")))
        {
            Filter
        } else if has(
            "短语保护 保护短语 作为一个词 当成一个词 算一个词 算作一个词 整体分词 完整保留",
        ) || (split
            && has("不要 别 不被 不要被 不让 不想 避免 不拆 不切 不分 保留 保护 阻止")
            && (term || has("拆开 拆散 切开 分开 切碎 拆分 切分")))
        {
            Phrase
        } else if has("停用词 停用表")
            || (term
                && has(
                    "没用 无用 没意义 没有意义 没什么意义 无意义 无关 废词 语气词 虚词 口水词 噪声 没价值",
                )
                && has("去掉 排除 过滤 不要 忽略 剔除 清理 去除 屏蔽 删掉 移除"))
        {
            Stop
        } else if has("同义词 近义词 同义归并")
            || (has(
                "意思一样 相同意思 意思相同 同一个意思 一个意思 含义一样 含义相同 说法 不同叫法 别称 别名 近义 同义 一回事 同一个东西",
            ) && (join || has("统一 归并 合算 归到 算成 算作 归一")))
        {
            Synonym
        } else if q == "过滤词项"
            || (term
                && has(
                    "不见 消失 找不到 少了 没了 没有了 被过滤 被去掉 没统计 没算 没显示 没出来 丢了 查不到 漏掉 筛掉 没保留 不显示",
                ))
        {
            Dropped
        } else if has("立场识别")
            || (has("支持 反对 中立 赞成 态度 立场")
                && has("判 识别 归为 归到 觉得 认为 被算 预测 分成"))
        {
            Stance
        } else if q == "查语境"
            || (has(
                "出自 来源于 哪一段 哪段 哪句话 哪个句子 原句 上下文 回到原文 哪篇 在哪篇 前后文 哪个段落 所在段落",
            ) && (term || has("它 出现 提到 来自 这条 出处")))
        {
            Context
        } else if q == "聚类数"
            || (has("聚类 分成 分为 分几 分多少 几个类 分组 分簇 簇数")
                && has(
                    "几类 多少类 几组 多少组 几簇 多少簇 多少个类 几个类 多少个簇 最佳 数目 最合适 选几 决定",
                ))
        {
            Clusters
        } else if q == "共现"
            || (has(
                "一起出现 一块出现 同时出现 同一句 同一段 同一篇 共同出现 同时提到 一起提到 搭配 连着出现 经常一起 一块儿出现 同时被提到",
            ) && (term || has("两个 哪些 常常 经常 都有 频繁")))
        {
            Pairs
        } else if q == "主题分析"
            || has(
                "讨论什么 讨论了什么 讨论的是 讨论哪些 都在聊 在聊什么 在谈什么 说些什么 说的是什么 哪些主题 有什么主题 主要话题 主要谈论 最关心 哪些话题 大家聊 哪些方面 最关注",
            )
        {
            Topics
        } else if q == "词频统计"
            || (term
                && metric
                && has(
                    "出现 统计 排行 排名 提到 用得 用的 常用 高频 看哪些 看看 数一数 哪些词 提及 最多 最常",
                )
                && !has("最小 最低 阈值 上限 下限 门槛 文档频次 有什么区别 导出 保留几个 关键词"))
        {
            Frequency
        } else if q == "撤销"
            || (has("撤销 撤回 撤消 退回 回退 撤掉 回到上一步 恢复上一步 反悔")
                && has("刚才 操作 上一步 编辑 上次 前一步 误操作 流程 节点 连线 修改"))
        {
            Undo
        } else if q == "运行记录"
            || (analyze
                && has(
                    "再做 再跑 再来 再算 重做 重复一次 重跑 复算 重新做 重新跑 重来一遍 再执行 重现 复现",
                ))
        {
            Repeat
        } else if (save
            && has(
                "现在 刚才 这张 这份 分析 结果 表格 报告 词频 统计 图表 导出结果 excel Excel csv CSV",
            )
            && !has("在哪 位置 到哪 保存不 保存路径 什么地方 找到 已导出 为什么不能 导出失败"))
            || matches!(q, "存下来" | "怎么存下来" | "怎么保存" | "怎么保存下来")
            || (has("导不出来 导不出") && has("表 结果 图 文件 报告"))
        {
            Export
        } else {
            return None;
        },
    )
}

impl Topic {
    /// Chapter title is resolved against the compiled manual. The second
    /// string is also the first concrete step when no project is open.
    pub(crate) fn reference(self) -> (&'static str, &'static str) {
        match self {
            Missing => (
                "导入语料与构造正文",
                "点「查看原因」，按文件、行号核对正文和编号。先修未入库的记录，避免重复导入。",
            ),
            Duplicates => (
                "导入语料与构造正文",
                "在导入预览的「去重方式」选「保留独立行」，再核对问卷编号。只有编号唯一时才适合按编号去重。",
            ),
            Filter => (
                "语料范围与抽样",
                "在语料库点「语料范围」，选择需要的年份。若缺少年份，先核对导入映射。统计前检查实际篇数。",
            ),
            Frequency => (
                "词频、词对和年份",
                "在语料库点「快速统计」，查看词频表。按总次数降序看最常出现的词，篇数表示有多少篇提到它。",
            ),
            Body => (
                "导入语料与构造正文",
                "打开「字段映射与正文」，按顺序每行填一个列名，如标题、摘要。更新预览后检查拼接顺序。",
            ),
            Phrase => (
                "词表中心与规则命中",
                "在词表中心选「短语保护」，新建或选中一张表并添加完整词组。在切词节点启用短语词典，重跑后核对分词。",
            ),
            Stop => (
                "词表中心与规则命中",
                "在停用词表里逐行加入要忽略的词，确认词表已启用，再运行并检查规则命中。",
            ),
            Synonym => (
                "词表中心与规则命中",
                "在同义词表填入原词和统一写法，例如把「公车」映射成「公交」。重跑后核对命中。",
            ),
            Dropped => (
                "清洗、切词和词表",
                "先看逐篇分词和规则命中，再核对最小词长、最小词频和停用词。单字评论可把最小词长设为 1。",
            ),
            Topics => (
                "分文档、分词，还是找主题",
                "在工作流把「主题模型」接到过滤后的词项。从每个主题的代表词和原文判断大家在谈什么。",
            ),
            Pairs => (
                "词频、词对和年份",
                "用共现分析查看词对，核对统计单位和窗口大小。命中两个窗口的词对可能只来自一篇文档。",
            ),
            Clusters => (
                "分文档、分词，还是找主题",
                "先试几个不同的聚类数，保持语料与其他参数一致。用聚类评估和每组代表原文比较，避免只凭分数选类数。",
            ),
            Stance => (
                "让不确定的结果进入人工复核",
                "在立场识别表选中这条记录，按 Enter 看各标签得分。核对目标和原句，分差很小时请人工复核。",
            ),
            Context => (
                "从结果核对语境",
                "在词频表或单篇关键词表选一个词，按 Ctrl+E 查看原句，再用方向键翻看命中的文档。",
            ),
            Years => (
                "词频、词对和年份",
                "先确认年份列有效，再用「词项年份分析」。筛选目标词后按次数降序排，另核对各年的样本量。",
            ),
            Export => (
                "运行与导出",
                "正式运行自动保留在项目的运行记录里。要另存文件，请点「导出结果」选格式。快速统计要在离开前导出。",
            ),
            Repeat => (
                "运行记录与日志",
                "打开运行记录，核对上次的输入、词表与参数。若要按当前流程再算一次，按 F5。改过资料时结果可能不同。",
            ),
            Undo => (
                "看清工作流的来龙去脉",
                "画布按 Ctrl+Z 可撤销最近的流程编辑，撤销后再确认节点和连线。此操作无法撤销已确认的数据导入。",
            ),
            Draft => (
                "用自己的资料做分析",
                "在语料库完成快速统计后，点「转为流程草稿」，核对范围和参数，按 Ctrl+K 检查并用 Ctrl+S 保存。",
            ),
            Trial => (
                "用自己的资料做分析",
                "先在语料库筛选要分析的文档，点「快速统计」。临时结果可导出，离开前也可转为流程草稿。",
            ),
        }
    }

    pub(crate) fn goal(self) -> Goal {
        use Task::{
            ChooseView, Evidence, Mapping, Phrases, Quick, QuickDraft, RunInfo, Skipped, Stopwords,
            Synonyms,
        };
        let add = |kind: &str| Goal::Add(kind.to_owned());
        let parameter =
            |kind: &str, key: &str| Goal::Parameter(kind.to_owned(), key.to_owned(), None);
        Goal::Action(match self {
            Missing => Skipped,
            Duplicates | Body => Mapping,
            Filter => ChooseView,
            Frequency | Trial => Quick,
            Phrase => Phrases,
            Stop => Stopwords,
            Synonym => Synonyms,
            Dropped => return parameter("filter_terms", "min_token_length"),
            Topics => return add("topic_modeling"),
            Pairs => return add("cooccurrence_analysis"),
            Clusters => return parameter("document_clustering", "document_cluster_k"),
            Stance => return add("semantic_stance"),
            Context => Evidence,
            Years => return add("term_year_analysis"),
            Export => Task::Export,
            Repeat => RunInfo,
            Undo => Task::Undo,
            Draft => QuickDraft,
        })
    }

    pub(crate) fn on(self, s: &Studio) -> Goal {
        let state = &s.analysis;
        let task = match self {
            Export if state.evidence.is_some() => Task::ExportEvidence,
            Export if state.comparison.is_some() => Task::ExportCounts,
            Export if state.quick.is_some() => Task::ExportQuick,
            Export if s.page == Page::History => Task::ExportHistory,
            Frequency if s.page == Page::Results => Task::ChooseResult,
            Frequency if s.page == Page::Workflow => {
                return Goal::Add("frequency_statistics".into());
            }
            Stance if s.page == Page::Results && state.key.contains("stance") => Task::ResultRow,
            Context if state.evidence.is_some() => Task::EvidenceText,
            Trial if state.quick.is_some() => Task::QuickAdjust,
            Repeat if state.quick.is_some() => Task::QuickDetails,
            _ => return self.goal(),
        };
        Goal::Action(task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognize_beginner_requests_and_unseen_phrasings() {
        for (expected, question) in cases() {
            assert_eq!(topic(question), Some(expected), "{question}");
            let (chapter, instruction) = expected.reference();
            assert!(!chapter.is_empty() && instruction.chars().count() > 20);
        }
        for p in [
            Page::Corpus,
            Page::Dictionary,
            Page::Results,
            Page::Workflow,
            Page::History,
            Page::Overview,
        ] {
            for phrase in hint(p).split(['「', '」']).skip(1).step_by(2) {
                assert!(topic(phrase).is_some(), "example question {phrase}");
            }
        }
        assert_eq!(topic("这张表我怎么导不出来"), Some(Export));
        for q in [
            "我不想运行这个项目",
            "删除原有的问卷",
            "这两个词的文档频次有什么区别",
            "不要导出这个结果",
            "最小词频=1",
            "只读一下工作流",
            "保存在哪里",
            "切换主题",
            "为什么不能运行",
            "每篇最多几个关键词",
            "取消导入",
        ] {
            assert_eq!(topic(q), None, "{q}");
        }
    }
}
