//! Local explanations read the same selection and prerequisites as Studio.
//! A suggested goal is inert. Only the user can choose to act on it.
use super::{Goal, Stage, Track, tasks::Task};
use crate::{Page, Studio, Value, clip, dictionary::dictionary_label, field, results, rows};
use textflow_core::{result_base, workflow::CatalogEntry};
use textflow_models::{State, Task as ModelTask};

#[derive(Clone, Debug)]
pub(crate) struct Answer {
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) next: Option<Goal>,
}

impl Answer {
    fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            next: None,
        }
    }
    fn suggest(mut self, s: &Studio, task: Task) -> Self {
        if s.editor.is_none() && s.busy.is_none() && task.blocked(s).is_none() {
            self.next = Some(Goal::Action(task));
        }
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Question {
    Here,
    Next,
    Environment,
    Project,
    Node,
    Run,
    Export,
    ExportLocation,
    Frequency,
    Result,
    Models,
    Inference,
    InferenceAudit,
    Mapping,
    Import,
    Skipped,
    Dictionary,
    Compare,
    Personal,
    Help(Task),
    Control,
    Catalog,
}

// A question mark alone is not enough. In particular "最小词频设为 3？"
// still belongs to the normal prefill/confirmation flow.
fn question(text: &str) -> Option<Question> {
    use Question::*;
    if text.len() > 768 {
        return None;
    }
    let text = text.trim();
    let q = text
        .trim_end_matches(['?', '？', '。', '!', '！'])
        .split_whitespace()
        .collect::<String>()
        .to_lowercase();
    let has = |words: &str| words.split_ascii_whitespace().any(|w| q.contains(w));
    // A short follow-up is a request for direction, not a search for any
    // command whose instructions happen to contain the words “下一步”.
    if matches!(q.as_str(), "下一步" | "接下来" | "接下来呢" | "然后呢") {
        return Some(Next);
    }
    if let Some((task, value)) = Studio::orb_preference(text) {
        // The settings pickers always open at the saved value. Do not
        // suggest a value has already been filled or applied.
        return match value {
            _ if task == Task::InferenceBackend => (text != task.title()).then_some(Inference),
            Some(v) if task == Task::ReserveMemory && v.contains("多少") => {
                Some(Help(Task::HowMemory))
            }
            Some(_) => Some(Help(task)),
            // A specific control request belongs to the normal picker, not
            // the generic explanation about how much memory to reserve.
            None => None,
        };
    }
    let explicit = has(
        "怎么 怎样 如何 为什么 为何 什么 哪 区别 差别 不一样 不同 多少 能否 能不能 要不要 是不是 有没有 吗 啥 咋 有何 几篇 然后呢 下一步呢",
    ) || text.ends_with(['?', '？']) && has("下一步 这页 这个 当前 这次 需要");
    if !explicit
        || q.starts_with("咨询·")
        || has("= ＝ 设为 设成 设置为 设置成 调整为 调整到 改成 改为 调到")
        || has("帮我 替我 给我 请把 请将 删除 移除 清空 覆盖 卸载 取消 丢弃 不要导入 放弃修改 批量修改")
        || "把 将 请打开 请运行 请导出 麻烦 我想 我要 定位 跳到 前往 带我 找到 确认 打开 进入 切换到 选中这个 点击 运行当前 运行这个 导出当前 导出这个 添加节点"
            .split_ascii_whitespace()
            .any(|p| q.starts_with(p))
    {
        return None;
    }
    Some(
        if has("下一步 接下来 然后呢 从哪开始 如何开始 怎样开始 怎么开始")
        {
            Next
        } else if has("当前环境 运行环境 这个环境 什么环境 我在哪 当前状态 什么版本")
        {
            Environment
        } else if has("按钮 控件 开关 这个选项 这个字段 这个参数") {
            Control
        } else if has("短语保护 保留短语 保护短语 不被拆 别拆开 不要拆 保持完整")
        {
            Help(Task::Phrases)
        } else if has("停用词") && !has("生效 命中 节点") {
            Help(Task::Stopwords)
        } else if has("同义词") && !has("生效 命中 节点") {
            Help(Task::Synonyms)
        } else if has("导出 保存到") && has("哪 位置 文件夹 目录") {
            ExportLocation
        } else if has("导出 导不出 导不了") {
            Export
        } else if has(
            "vulkan gpu 显卡 推理引擎 运算引擎 计算引擎 推理后端 计算后端 运算后端 specialized ort rten 专用cpu",
        ) && !has("命令行 textflowcompute cli")
        {
            if has("实际 验证 生效 看出 怎么看 在跑 用上 命中") {
                InferenceAudit
            } else {
                Inference
            }
        } else if has("模型 权重 下载 联网 断网 离线") && !has("主题模型 聚类模型 节点")
        {
            if has("怎么选 选哪个 适合 选择模型 选择本地模型") {
                Help(Task::HowModels)
            } else {
                Models
            }
        } else if has("自己 我的") && has("资料 文件 数据 语料") && !has("多少 跳过 乱码 映射")
        {
            Personal
        } else if has("标题 题名 摘要 正文 列名 映射 拼接") && has("列 拼 映射 合并 摘要 组合 连接")
        {
            Mapping
        } else if has("跳过 少了几行 没导进来 去重") && !has("节点") {
            Skipped
        } else if has("乱码 表头 分隔符 工作表") {
            Help(Task::HowImport)
        } else if has("词表 词典 停用词 同义词 短语 分词不对 切错") && !has("节点")
        {
            Dictionary
        } else if has("导入 导进来 读入文件") {
            Import
        } else if has("连线 接线 连起来 连接节点 怎么连接") && !has("上游 下游 输入 输出")
        {
            Help(Task::Link)
        } else if has("对照 对比 比较 不同 差异") && has("运行 两次 两轮 上次 前后")
        {
            Compare
        } else if has("运行记录 执行计划 参数快照") && !has("无法 没有 不能") {
            Help(Task::RunInfo)
        } else if has("运行 执行 跑不 跑起来 跑不了 不能跑 没法跑 f5") {
            Run
        } else if has("节点 该参数 上游 下游 输入端口 输出端口") {
            Node
        } else if has("哪里出现 出现在哪 哪些文章 哪些文档 查原文 回到原文 查语境 上下文")
        {
            Help(Task::Evidence)
        } else if has("词频 文档频次 文档频率 tf和df tf与df df和tf tf/df")
            && !has("最小 最低 阈值 门槛 怎么做 怎么统计 词频表 词频统计 占比 篇均频次")
        {
            Frequency
        } else if has(
            "结果 这行 这一行 这条记录 选中行 这张表 共现次数 词频表 这一列 这列 占比 篇均频次",
        ) {
            Result
        } else if has("快速统计 快速分析") {
            Help(Task::Quick)
        } else if has("聚类 主题模型") && has("区别 选择 怎么选") {
            Help(Task::HowCluster)
        } else if has("关键词算法 关键词提取") && has("区别 选择 怎么选") {
            Help(Task::HowKeywords)
        } else if has("两篇文档 两篇文章") && has("比较 对比 相似") {
            Help(Task::HowCompare)
        } else if has("抽样 限定样本 限制范围") {
            Help(Task::HowSampling)
        } else if has("内存 资源监控 预留多少") {
            Help(Task::HowMemory)
        } else if has("当前项目 这个项目 项目里 项目有 项目中 几篇文档 多少篇")
            && !has("为什么 为何 怎么 如何 怎样")
        {
            Project
        } else if has(
            "这页 这里 这个页面 当前页 当前选中 选中的 这一页 这个界面 在做什么 能做什么 能做啥",
        ) {
            Here
        } else if has("什么 含义 用处 默认值 多少 参数 解释 啥意思 有何") {
            Catalog
        } else {
            return None;
        },
    )
}

/// Read-only. Return None for non-questions and unrecognized questions so
/// command search, field targeting and confirmation keep their normal paths.
fn asks_for_figure(query: &str) -> bool {
    ["词云", "排行图", "权重列", "映射词项"]
        .iter()
        .any(|s| query.contains(s))
        && [
            "怎么",
            "如何",
            "为什么",
            "什么",
            "能否",
            "支持",
            "可以",
            "区别",
            "哪一列",
            "哪列",
            "？",
            "?",
        ]
        .iter()
        .any(|s| query.contains(s))
}

fn asks_for_comparison(query: &str) -> bool {
    [
        "处理前后",
        "清洗前后",
        "过滤掉",
        "被过滤",
        "被删了",
        "被删除",
        "被替换",
        "对照原文",
        "词不见了",
    ]
    .iter()
    .any(|x| query.contains(x))
        && [
            "怎么",
            "怎样",
            "如何",
            "为什么",
            "哪里",
            "哪一步",
            "能否",
            "原因",
            "？",
            "?",
        ]
        .iter()
        .any(|x| query.contains(x))
}

fn asks_for_profile(query: &str) -> bool {
    [
        "整表概况",
        "缺失率",
        "多少缺失",
        "缺了多少",
        "不同值",
        "整张表的平均",
        "整列的平均",
        "列统计",
    ]
    .iter()
    .any(|x| query.contains(x))
        && [
            "怎么",
            "如何",
            "哪里",
            "为什么",
            "能否",
            "多少",
            "什么意思",
            "？",
            "?",
        ]
        .iter()
        .any(|x| query.contains(x))
}

pub(crate) fn answer(s: &Studio, query: &str) -> Option<Answer> {
    use Question::*;
    if s.editor.is_none() && asks_for_comparison(query) {
        return Some(Answer::new(
            "核对一篇文档的处理过程",
            "在「语料库」选一篇文档，按 Ctrl+Shift+E，选择当时的运行。在「查看关联行或处理前后」选「对照处理前后」。有多条路径时，先核对表名。\n\n想知道某个词为什么没了，先看「应用词典」，再看「过滤词项」。底色标出变化，序号从 1 起算。长文可以在「下一步」定位到某一处变化。只有选「固定完整对照」并确认才会存入项目。",
        ));
    }
    if s.editor.is_none() && asks_for_profile(query) {
        let action = if s.can_profile() {
            "按 Ctrl+Shift+U 打开「整表概况」，选择想核对的列。"
        } else {
            "打开已运行的分析结果。也能在工作流点节点的眼睛，选输入或输出，点「预览产物」。看到表格后按 Ctrl+Shift+U。"
        };
        return Some(Answer::new(
            "先核对整张表",
            format!(
                "{action}\n\n它会读取这次运行的全部行。空值、空白文本和没有这个字段的行会分开列出。平均值只统计数值，编号样的文本不会自动参与。"
            ),
        ));
    }
    if s.editor.is_none() && asks_for_figure(query) {
        let answer = Answer::new(
            "从一张表做词云和排行",
            "已有词频表就从它的输出连线。表在别处？用「数据表输入」选择本地文件、历史表，或粘贴带列名的表格。\n\n接上「映射词项与权重」。term 是词项。想知道出现几次，选 tf。想知道多少篇提到它，选 df。\n\n再接「词云图」或「排行图」，按 F5，在分析结果里选图。字越大，所选权重越高。精确比较请看排行和数值。",
        );
        return Some(answer.suggest(s, Task::AddNode));
    }
    if s.editor.is_none()
        && let Some(topic) = super::language::topic(query)
    {
        return Some(plain_help(s, topic));
    }
    let intent = question(query)?;
    if let Some(editor) = &s.editor
        && matches!(intent, Here | Next | Control | Catalog)
    {
        return Some(form_info(&editor.form, query, |key| {
            editor.orb_explain(key)
        }));
    }
    let asks_about_row = ["这行", "这一行", "这条记录", "这张表", "选中行"]
        .iter()
        .any(|k| query.contains(k));
    Some(match intent {
        Here => context(s),
        Next => next(s),
        Environment => environment(s),
        Project => project(s),
        Node => catalog_answer(s, query).unwrap_or_else(|| node(s, query)),
        Catalog => catalog_answer(s, query).or_else(|| {
            named_control(s.page, query).map(|t| Answer::new(t.title(), t.how()))
        })?,
        Control => catalog_answer(s, query).unwrap_or_else(|| control(s, query)),
        Run => run(s),
        Export => export(s),
        ExportLocation => export_location(s),
        Frequency => frequency(s),
        Result if s.page != Page::Results && asks_about_row => context(s),
        Result => metric(s, query).unwrap_or_else(|| result(s)),
        Models => models(s),
        Inference => Answer::new(
            Task::InferenceBackend.title(),
            format!(
                "在「设置 → 本机计算 → 推理引擎」手动选择，当前默认是「{}」。清洗和词频统计不调用模型，不受影响。默认值用于新建的语义方案和支持切换引擎的新增节点。在「工作流 → 语义分析」可单独选引擎，已有流程请双击模型节点修改。RTen 用 CPU。Windows x64 上的 Vulkan GPU 需兼容驱动，免装加速包。只有 ONNX Runtime CPU 需要另装 ort-cpu-x64。",
                textflow_core::semantic::backend_label(s.prefs.inference_backend.name())
            ),
        ).suggest(s, Task::InferenceBackend),
        InferenceAudit => Answer::new(
            "核对本次推理",
            "在「运行记录 → 计划」查看语义节点。vk-coop 表示 FP16 协作矩阵，vk-tiled 表示 FP32 分块。若全部命中缓存，本次没有重新推理。",
        ).suggest(s, Task::Plan),
        Mapping => mapping(s),
        Import if s.import.active => preview(s),
        Import => Answer::new(
            "导入资料",
            "按 Ctrl+I 选择 TXT、CSV、Excel 或 JSON。预览时检查编码、表头和正文来源，确认导入后核对新增篇数。",
        ).suggest(s, import_task(s)),
        Skipped => skipped(s),
        Dictionary => dictionary(s),
        Compare => compare(s),
        Personal => own_data(s),
        Help(task) => help(s, task),
    })
}

pub(super) fn plain_help(s: &Studio, topic: super::language::Topic) -> Answer {
    use super::language::Topic;
    if topic == Topic::Missing {
        return skipped(s);
    }
    if topic == Topic::Body {
        return mapping(s);
    }
    if topic == Topic::Export {
        return export(s);
    }
    let goal = topic.on(s);
    let title = goal.title(s);
    let mut body = topic.reference().1.to_owned();
    let mut next = goal;
    if let Goal::Action(task) = next
        && let Some(reason) = task.blocked(s)
    {
        let fallback = match topic {
            Topic::Duplicates if !s.import.active => Some(import_task(s)),
            Topic::Context | Topic::Stance if !s.result_choices().is_empty() => {
                Some(Task::ChooseResult)
            }
            Topic::Draft | Topic::Context | Topic::Frequency if !s.ws.corpus.is_empty() => {
                Some(Task::Quick)
            }
            Topic::Repeat if !s.graph.draft.nodes.is_empty() => Some(Task::Check),
            Topic::Filter | Topic::Draft | Topic::Context | Topic::Frequency | Topic::Trial
                if s.ws.corpus.is_empty() =>
            {
                Some(import_task(s))
            }
            _ => None,
        };
        if let Some(task) = fallback.filter(|t| t.blocked(s).is_none()) {
            next = Goal::Action(task);
        } else {
            body = format!("{reason}{body}");
            return Answer::new(title, body);
        }
    }
    if s.analysis.quick.is_some() && matches!(next, Goal::Add(_) | Goal::Parameter(..)) {
        body.push_str("当前是快速统计，请先核对统计参数再决定是否转为流程。");
        return Answer::new(title, body).suggest(s, Task::QuickDetails);
    }
    if s.project().is_none() && !matches!(next, Goal::Action(_)) {
        return Answer::new(title, body).suggest(s, Task::NewProject);
    }
    Answer {
        title,
        body,
        next: Some(next),
    }
}

fn environment(s: &Studio) -> Answer {
    let project = s.project().map_or_else(
        || "未打开项目".into(),
        |p| format!("项目「{}」", clip(&p.name, 18)),
    );
    let state = if !s.ready {
        "正在加载工作区"
    } else if s.busy.is_some() {
        "后台任务进行中"
    } else if s.import.active {
        "正在预览待导入文件"
    } else if s.graph.dirty {
        "工作流有未保存的修改"
    } else {
        "当前没有运行中的任务"
    };
    Answer::new(
        format!("TextFlow Studio {}", env!("CARGO_PKG_VERSION")),
        format!(
            "{project}，当前页面是「{}」。{state}。可在资源监控中查看本机内存预算。",
            s.page.label()
        ),
    )
    .suggest(s, Task::Monitor)
}

fn form_info(
    form: &crate::Form,
    query: &str,
    explain: impl Fn(&str) -> Option<(String, String)>,
) -> Answer {
    let field = form
        .fields
        .iter()
        .filter(|f| !f.label.is_empty() && !f.key.is_empty() && query.contains(&f.label))
        .filter_map(|f| explain(&f.key))
        .max_by_key(|(title, _)| title.len());
    if let Some((title, hint)) = field {
        return Answer::new(clip(&title, 25), clip(&hint, 106));
    }
    let body = if form.detail.trim().is_empty() {
        format!(
            "当前窗口的确认按钮是「{}」。请先核对内容，按 Esc 可关闭当前窗口。",
            form.confirm
        )
    } else {
        clip(&form.detail, 106)
    };
    Answer::new(clip(&form.title, 25), body)
}

fn help(s: &Studio, task: Task) -> Answer {
    let explanation = match task {
        Task::Threads => {
            "线程数未预填。请在「计算线程」中手动选择可用的数值，核对后点「保存设置」。重启应用后生效。"
        }
        Task::ReserveMemory => {
            "预留量未预填。请在资源监控的「给系统预留」中手动输入 GiB 数值，核对后点「应用」。"
        }
        Task::Theme | Task::Material | Task::Motion => {
            "打开后显示当前设置。请手动选择希望使用的选项，核对后点「应用」。"
        }
        Task::HowModels => {
            "先确定任务和文本语言。文本检索看向量模型，情感、实体和重排各有对应模型。模型中心的详情会列出用途和支持语言。"
        }
        Task::HowImport => {
            "在预览的「读取设置」中核对编码和分隔符。Excel 还要确认工作表和真正的表头行，再重新预览。"
        }
        Task::HowCluster => {
            "文档聚类把相似文档分在一起。关键词聚类分组的是词。主题模型则用一组代表词描述主题，一篇文档可涉及多个主题。"
        }
        Task::HowKeywords => {
            "想找某篇突出的词，可从 TF-IDF 开始。想找文中关联紧密的词，可试 TextRank。先分清单篇和全项目排名，在同一范围内比较。"
        }
        Task::HowCompare => {
            "先用相同的清洗、分词和词表处理两篇文档，再看相似文档表。按两篇的文档编号找到对应行，核对使用的方法和原文。"
        }
        Task::HowSampling => {
            "语料库的筛选只改变当前列表。要固定分析范围，用「设为流程输入」，再检查预览中的实际篇数。"
        }
        Task::HowMemory => {
            "在资源监控查看可用内存和系统预留。工作流检查可估算本次需求，超出预算时先缩小输入范围。"
        }
        _ => task.how(),
    };
    let mut body = explanation.to_owned();
    if let Some(reason) = task.blocked(s) {
        body = format!("{reason}{}", clip(explanation, 74));
    }
    Answer::new(task.title(), body).suggest(s, task)
}

// Match a full task title first, then only unambiguous quoted UI labels
// on this page. Similar controls elsewhere must not win by list order.
fn named_control(page: Page, query: &str) -> Option<Task> {
    let tasks = super::tasks::TASKS
        .iter()
        .copied()
        .filter(|t| t.page() == page && t.guide_topic().is_none());
    if let Some(task) = tasks
        .clone()
        .filter(|t| query.contains(t.title()))
        .max_by_key(|t| t.title().len())
    {
        return Some(task);
    }
    let mut matches = tasks.filter(|t| {
        t.how()
            .split('「')
            .skip(1)
            .filter_map(|span| span.split_once('」'))
            .any(|(label, _)| label.chars().count() >= 2 && query.contains(label))
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn control(s: &Studio, query: &str) -> Answer {
    if let Some(t) = named_control(s.page, query) {
        return Answer::new(t.title(), t.how());
    }
    if s.coach.visible()
        && let Some(goal) = &s.coach.goal
        && goal.page() == s.page
        && query.contains("这个")
    {
        return Answer::new(goal.title(s), clip(&goal.how(s), 115));
    }
    Answer::new(
        "请写出控件名称",
        format!(
            "当前在「{}」。输入按钮或字段的完整名称，例如「快速统计有什么用」，就能查看对应说明。",
            s.page.label()
        ),
    )
}

fn export_location(s: &Studio) -> Answer {
    if let Some(receipt) = &s.export {
        let count = rows(&receipt["files"]).len();
        if count > 0 {
            return Answer::new("最近一次导出",format!("本次打开项目后，最近一次导出生成了 {count} 个文件。查看「最近导出」可核对目录和文件名。"))
                .suggest(s,Task::RecentExport);
        }
    }
    Answer::new(
        "导出文件的位置",
        "正式结果保存在项目的 exports 目录。本次会话还没有可显示的导出清单，可打开项目目录核对。",
    )
    .suggest(s, Task::ProjectFolder)
}
fn own_data(s: &Studio) -> Answer {
    let mut answer = Answer::new("分析自己的资料", s.personal_intro());
    answer.next = Some(Goal::Path(Track::Personal));
    answer
}

fn import_task(s: &Studio) -> Task {
    if s.teaching_project() || s.has_example_track() || s.short_project() {
        Task::NewProject
    } else {
        Task::ImportCorpus
    }
}

fn next(s: &Studio) -> Answer {
    if let Some(progress) = &s.progress {
        return Answer::new(
            "当前任务正在处理",
            format!("{}。等任务结束后再核对结果。", clip(&progress.message, 60)),
        );
    }
    if s.coach.lesson()
        && let Some(b) = &s.coach.book
        && b.valid()
        && b.stage() != Stage::Complete
    {
        let step = b.stage();
        let body = if matches!(step, Stage::Workshop(..)) && b.ready(s) {
            format!(
                "这一步已完成。点「返回练习」，再点「下一步」继续到「{}」。",
                b.step(b.index + 1).title()
            )
        } else {
            step.how(s, b.course)
        };
        return Answer::new(format!("第 {} 步 · {}", b.index + 1, step.title()), body);
    }
    if s.import.active {
        return preview(s);
    }
    if s.analysis.quick.is_some() {
        return export(s);
    }
    if s.project().is_none() || s.ws.corpus.is_empty() || s.graph.draft.nodes.is_empty() {
        return project(s);
    }
    if s.graph.dirty || s.project().is_some_and(|p| p.latest().is_none()) {
        return run(s);
    }
    result(s)
}

fn project(s: &Studio) -> Answer {
    let Some(p) = s.project() else {
        return Answer::new("先选一个项目","从「全部项目」进入已有项目，或创建空白项目。第一次使用可在精灵球选「查法条里的“退货”」，对照词频与原文。")
            .suggest(s,Task::Practice);
    };
    let (hint, task) = if s.import.active {
        ("还有导入预览，先确认正文来源。", Task::Mapping)
    } else if s.teaching_project() {
        (
            "参考项目已有 NASA 题录和工作流。先在「语料库」核对英文标题和来源，再按 F5 运行。",
            Task::ReadTutorial,
        )
    } else if s.ws.corpus.is_empty() {
        if s.has_example_track() {
            ("跟随精灵提示，先预览随附的原始资料。", Task::HowFirst)
        } else {
            ("按 Ctrl+I 选文件，也可以手动新建文档。", Task::ImportCorpus)
        }
    } else if s.graph.draft.nodes.is_empty() {
        (
            "画布为空。先添加「语料输入」，再连接处理和分析节点。",
            Task::AddNode,
        )
    } else if s.graph.dirty || p.run_history.is_empty() {
        ("按 Ctrl+K 核对流程输入，按 F5 保存并运行。", Task::Check)
    } else {
        ("可在分析结果中选一行，核对原文。", Task::ChooseResult)
    };
    Answer::new(
        clip(&p.name, 25),
        format!(
            "项目有 {} 篇文档，当前流程有 {} 个节点，已保存 {} 次运行。{hint}",
            s.ws.corpus.len(),
            s.graph.draft.nodes.len(),
            p.run_history.len()
        ),
    )
    .suggest(s, task)
}

fn preview(s: &Studio) -> Answer {
    let samples = rows(&s.import.preview["samples"]);
    if s.import.stale {
        return Answer::new(
            "导入预览已失效",
            "文件或读取条件有变化。先重新预览，再核对正文和必填字段。",
        )
        .suggest(s, Task::Reinspect);
    }
    if let Some(failed) = samples.iter().find(|item| item["error"].is_string()) {
        return Answer::new(
            "有文件未能读取",
            format!(
                "{}。核对编码、分隔符、表头行或工作表。",
                clip(field(failed, "error"), 50)
            ),
        )
        .suggest(s, Task::RepairImport);
    }
    let sample = samples.get(s.import.file);
    let n = sample.and_then(|v| v["count"].as_u64());
    let size = n.map_or(String::new(), |n| format!("选中文件有 {n} 行。"));
    if !s
        .pending_body_columns(s.import_suggestion().as_ref())
        .is_empty()
    {
        return Answer::new(
            "先选正文列",
            format!(
                "{size}点「使用建议」，核对「导入后」的文字和底部的保留条数。也可以点列名自己选。"
            ),
        );
    }
    Answer::new("文件还在预览",format!("共 {} 个文件。{size}对照「原始字段」和「导入后」。乱码或列错位时改「读取设置」，正文不对时改「字段映射与正文」。",samples.len()))
        .suggest(s,Task::Mapping)
}

fn preview_columns(sample: &Value, template: &str) -> String {
    let actual = rows(&sample["examples"]).iter().find_map(|example| {
        let names = rows(&example["text_sources"])
            .iter()
            .filter_map(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" → ");
        (!names.is_empty()).then_some(names)
    });
    let mut text = String::new();
    if let Some(names) = &actual {
        text.push_str(&format!("预览实际列为「{}」。", clip(names, 26)));
    }
    if !template.is_empty() && actual.as_deref() != Some(template) {
        text.push_str(&format!("模板为「{}」。", clip(template, 26)));
    }
    text
}

fn mapping(s: &Studio) -> Answer {
    let (prefix, task) = if s.import.active {
        if s.import.stale {
            return preview(s);
        }
        let names = textflow_core::ingest::field_list(&s.import.template).replace('\n', " → ");
        let text = rows(&s.import.preview["samples"])
            .get(s.import.file)
            .map_or_else(String::new, |sample| preview_columns(sample, &names));
        (text, Task::Mapping)
    } else {
        ("先按 Ctrl+I 打开导入预览。".into(), import_task(s))
    };
    Answer::new("用多列拼出正文",format!("{prefix}在「字段映射与正文」中每行填一个实际列名，如第一行标题、第二行摘要。选分隔符，点「更新预览」核对合并顺序。"))
        .suggest(s,task)
}

fn skipped(s: &Studio) -> Answer {
    let info = s
        .last_import
        .as_ref()
        .filter(|v| v["project_id"] == s.pid());
    let count = info.and_then(|v| v["skipped_rows"].as_u64());
    let (message, task) = if s.import.active {
        (
            "先看预览的可导入行数，点「字段映射与正文」检查正文列。".to_owned(),
            Task::Mapping,
        )
    } else if let Some(n) = count.filter(|n| *n > 0) {
        (
            format!("最近一次导入跳过 {n} 行。点「查看原因」核对文件和行号。"),
            Task::Skipped,
        )
    } else {
        (
            "这里还没有跳过记录。导入时请先核对预览的正文来源和可导入行数。".to_owned(),
            Task::HowImport,
        )
    };
    Answer::new("为什么少了文档",format!("{message}缺必填值或正文为空总会跳过。默认「按正文去重」也跳过正文或编号重复的行。「按编号去重」只查编号，缺号自动生成。「保留独立行」保留有效行，重复编号加 ~2 等后缀。预览下方可比较三种方式的入库数。"))
        .suggest(s,task)
}

fn dictionary(s: &Studio) -> Answer {
    let kind = dictionary_label(&s.dict.kind);
    let sheet = s
        .project()
        .and_then(|p| p.dictionary_set.collections.get(&s.dict.kind))
        .and_then(|c| c.tables.iter().find(|t| t.id == s.dict.table));
    let Some(sheet) = sheet else {
        return Answer::new("用词表调整分词和统计","要保留完整术语，选「短语保护」新建词表并添加词条。停用词可去掉无关词，同义词可统一写法。启用后重新运行。")
            .suggest(s,Task::Phrases);
    };
    let entry = selected(s, Page::Dictionary).filter(|_| s.dict.loaded["id"] == sheet.id);
    let term = entry.as_deref().map_or("", |v| field(v, "source"));
    let detail = if term.is_empty() {
        String::new()
    } else {
        format!("当前选中「{}」。", clip(term, 16))
    };
    let state = if sheet.enabled {
        "已启用"
    } else {
        "已停用"
    };
    Answer::new(
        format!("{kind} · {}", clip(&sheet.name, 16)),
        format!(
            "这张表{state}，共 {} 条。{detail}检查词条和节点开关是否启用，重新运行后再看处理结果。",
            sheet.entry_count
        ),
    )
    .suggest(
        s,
        if entry.is_some() {
            Task::EntryInfo
        } else {
            Task::SheetInfo
        },
    )
}

fn describe_node(def: &CatalogEntry) -> String {
    let names = |ports: &[textflow_core::workflow::Port]| {
        ports
            .iter()
            .take(3)
            .map(|p| clip(&p.label, 11))
            .collect::<Vec<_>>()
            .join("、")
    };
    let mut body = clip(def.description.trim_end_matches('。'), 52);
    if !body.is_empty() {
        body.push('。');
    }
    if !def.inputs.is_empty() {
        body.push_str(&format!("接收{}。", names(&def.inputs)));
    }
    if !def.outputs.is_empty() {
        body.push_str(&format!("输出{}。", names(&def.outputs)));
    }
    body
}

fn named_definition<'a>(catalog: &'a [CatalogEntry], query: &str) -> Option<&'a CatalogEntry> {
    catalog
        .iter()
        .filter(|d| {
            (!d.title.is_empty() && query.contains(&d.title))
                || (!d.kind.is_empty() && query.contains(&d.kind))
        })
        .max_by_key(|d| d.title.len())
}

// Prefer a node explicitly named by the user. For a shared option such as
// Top N, only use a selection when the user is looking at that canvas.
fn parameter<'a>(
    catalog: &'a [CatalogEntry],
    selected: Option<&str>,
    query: &str,
) -> Option<(&'a CatalogEntry, &'a textflow_core::workflow::Param)> {
    let named = named_definition(catalog, query).map(|d| d.kind.as_str());
    let mut best = None;
    let mut score = (0, false);
    let mut tied = false;
    for def in catalog
        .iter()
        .filter(|d| named.is_none_or(|kind| kind == d.kind))
    {
        for p in &def.params {
            let exact = !p.param_id.is_empty() && query.contains(&p.param_id);
            if !exact && (p.label.chars().count() < 2 || !query.contains(&p.label)) {
                continue;
            }
            let rank = (
                if exact { usize::MAX } else { p.label.len() },
                selected == Some(def.kind.as_str()),
            );
            if rank > score {
                score = rank;
                best = Some((def, p));
                tied = false;
            } else if score == rank {
                tied = true;
            }
        }
    }
    if tied { None } else { best }
}

fn param_value(p: &textflow_core::workflow::Param, value: &Value) -> Option<String> {
    // Never echo free text, tokens, private paths or structured editor data.
    match p.kind.as_str() {
        "number" if value.is_number() => Some(value.to_string()),
        "boolean" => value
            .as_bool()
            .map(|on| if on { "开启".into() } else { "关闭".into() }),
        "enum" => p
            .options
            .iter()
            .find(|v| v["value"] == *value)
            .and_then(|v| v["label"].as_str())
            .map(|label| clip(label, 18)),
        _ => None,
    }
}

fn param_explanation(p: &textflow_core::workflow::Param, current: Option<&Value>) -> String {
    let text = if !p.description.trim().is_empty() {
        clip(&p.description, 68)
    } else {
        match p.param_id.as_str() {
            "min_token_length" => {
                "词的字符数低于该值时会被过滤。要统计单字，先核对这里的门槛。".into()
            }
            "cooccurrence_window" => {
                "按分词后的词序划定统计范围。调小窗口，只保留距离更近的词对。".into()
            }
            "top_k_per_doc" => {
                "限制每篇文档最多保留的关键词数。减少这个值可以集中看排名靠前的词。".into()
            }
            _ => "双击节点查看参数说明和可选值。在表单确认后才会写入流程草稿。".into(),
        }
    };
    let actual = current
        .and_then(|v| param_value(p, v))
        .map_or(String::new(), |v| format!("草稿中为 {v}。"));
    let default =
        param_value(p, &p.default_value).map_or(String::new(), |v| format!("默认值为 {v}。"));
    format!("{actual}{default}{text}")
}

fn catalog_answer(s: &Studio, query: &str) -> Option<Answer> {
    let flow = &s.graph.draft;
    let selected = flow
        .node(&s.graph.selected)
        .filter(|_| s.page == Page::Workflow);
    let entries = &s.ws.node_definitions;
    if let Some((def, p)) = parameter(entries, selected.map(|n| n.node_type.as_str()), query) {
        let mut matching = flow.nodes.iter().filter(|n| n.node_type == def.kind);
        let existing = selected
            .filter(|n| n.node_type == def.kind)
            .or_else(|| matching.next().filter(|_| matching.next().is_none()));
        let current = existing.and_then(|n| n.config.get(&p.param_id));
        let mut info = Answer::new(
            format!("{} · {}", clip(&def.title, 12), clip(&p.label, 15)),
            param_explanation(p, current),
        );
        if existing.is_some()
            && s.busy.is_none()
            && s.editor.is_none()
            && s.analysis.quick.is_none()
        {
            info.next = Some(Goal::Parameter(def.kind.clone(), p.param_id.clone(), None));
        }
        return Some(info);
    }
    named_definition(entries, query).map(|_| node(s, query))
}

fn node(s: &Studio, query: &str) -> Answer {
    let flow = &s.graph.draft;
    let named = named_definition(&s.ws.node_definitions, query);
    if s.page == Page::Workflow
        && let Some(n) = flow.node(&s.graph.selected)
        && named.is_none_or(|d| d.kind == n.node_type)
    {
        let id = &n.node_id;
        let details = if query.contains("参数") {
            s.orb_params_explanation(id)
        } else if query.contains("输入") || query.contains("上游") {
            s.orb_ports_explanation(id, false)
        } else if query.contains("输出") || query.contains("下游") {
            s.orb_ports_explanation(id, true)
        } else {
            None
        };
        if let Some((title, body)) = details.or_else(|| s.orb_node_explanation(id)) {
            return Answer::new(title, body).suggest(s, Task::EditNode);
        }
    }
    if let Some(def) = named {
        return Answer::new(clip(&def.title, 24), describe_node(def));
    }
    Answer::new(
        "先选一个工作流节点",
        "在画布或节点列表选中一个节点，可查看它的输入、输出和参数。空画布先添加「语料输入」。",
    )
    .suggest(
        s,
        if flow.nodes.is_empty() {
            Task::AddNode
        } else {
            Task::NodeList
        },
    )
}

fn run(s: &Studio) -> Answer {
    if s.busy.is_some() {
        return Answer::new("当前任务还没结束", "等当前任务完成再运行，避免重复提交。");
    }
    if s.project().is_none() {
        return project(s);
    }
    if s.analysis.quick.is_some() {
        return Answer::new(
            "先结束临时统计",
            "离开快速统计会结束这次临时分析。需要保留的表先点「导出统计」，再点「返回语料库」并按 F5。",
        ).suggest(s, Task::ExportQuick);
    }
    if s.import.active {
        return preview(s);
    }
    if s.ws.corpus.is_empty() {
        return Answer::new(
            "还没有可分析的文档",
            "工作流需要已导入的语料。先按 Ctrl+I 选文件并确认导入，或在语料库点「新建文档」。",
        )
        .suggest(s, import_task(s));
    }
    if let Some(reason) = Task::Run.blocked(s) {
        return Answer::new("检查运行条件", reason).suggest(s, Task::AddNode);
    }
    let flow = &s.graph.draft;
    if flow.nodes.is_empty() {
        return Answer::new(
            "当前工作流为空",
            "按 Ctrl+G 从常用流程开始，双击展开每一步。也可以自己添加「选择项目语料」或「读取数据表」，连接后按 Ctrl+K 检查。",
        )
        .suggest(s, Task::AddNode);
    }
    if let Some(n) = flow.nodes.iter().find(|n| {
        !n.bypassed() && n.node_type.starts_with("wasm_") && s.ws.definition(&n.node_type).is_none()
    }) {
        return Answer::new(
            "节点缺少可用插件",
            format!(
                "「{}」需要的插件未启用或没有安装。先到设置核对插件版本和启用状态。",
                clip(&n.label, 24)
            ),
        )
        .suggest(s, Task::PluginInfo);
    }
    // Only validate the graph when asked. Never read files, visit the corpus,
    // forecast memory, start a worker or submit a run from an explanation.
    match textflow_core::inspect_workflow(flow) {
        Err(issue) => {
            let title = issue
                .node_id
                .as_deref()
                .and_then(|id| flow.node(id))
                .map_or_else(
                    || "工作流需要调整".into(),
                    |n| format!("检查「{}」", clip(&n.label, 20)),
                );
            Answer::new(
                title,
                format!(
                    "{}。按 Ctrl+K 查看检查详情。",
                    clip(issue.message.trim_end_matches('。'), 83)
                ),
            )
            .suggest(s, Task::Check)
        }
        Ok(plan) => {
            if let Some(message) = plan.independent.first() {
                return Answer::new(
                    "有些步骤需要修正",
                    format!(
                        "{}。按 Ctrl+K 核对受影响的路径。其余独立步骤可以继续，报告需确认后生成。",
                        clip(message.trim_end_matches('。'), 72)
                    ),
                )
                .suggest(s, Task::Check);
            }
            if let Some(id) = plan
                .models
                .iter()
                .find(|id| s.model_state(id) != State::Ready)
            {
                let name = textflow_models::model(id).map_or(id.as_str(), |m| m.name.as_str());
                return Answer::new("缺少可用的本地文件",format!("流程需要「{}」。请在模型中心刷新清单，核对来源和状态。内置文件异常时重新解压完整发行包。",clip(name,34)))
                    .suggest(s,Task::RefreshModels);
            }
            let hint = if s.graph.dirty {
                "F5 会先保存当前草稿。"
            } else {
                "按 F5 可启动运行。"
            };
            Answer::new("流程结构检查通过",format!("{hint}按 Ctrl+K 核对实际输入范围、词表和内存预算。若运行仍失败，请对照错误提示检查对应节点。"))
                .suggest(s,Task::Check)
        }
    }
}

fn models(s: &Studio) -> Answer {
    let mut total = 0;
    let mut ready = 0;
    let mut bundled = 0;
    for m in textflow_models::catalog()
        .iter()
        .filter(|m| m.task != ModelTask::Acceleration)
    {
        total += 1;
        if s.model_state(&m.id) == State::Ready {
            ready += 1;
            if s.bundled_model(&m.id) {
                bundled += 1;
            }
        }
    }
    let hint = if ready < total {
        "缺失时可从本地目录离线导入，内置异常请重新解压完整发行包。"
    } else {
        "当前无需另下模型。推理加速包可选。"
    };
    Answer::new("本地模型与离线使用",format!("词频和共现无需模型。模型清单中 {ready}/{total} 个可用，其中 {bundled} 个使用内置文件。{hint}"))
        .suggest(s,Task::RefreshModels)
}

fn export(s: &Studio) -> Answer {
    let (body, task) = if s.analysis.evidence.is_some() {
        (
            "当前是词项语境，可导出命中记录。若要导出整张结果表，按 Esc 返回结果再点「导出结果」。",
            Task::ExportEvidence,
        )
    } else if s.analysis.comparison.is_some() {
        (
            "当前是分支对照，导出范围取决于筛选条件。若列表为空，请先切回全部记录。",
            Task::ExportCounts,
        )
    } else if s.analysis.quick.is_some() {
        (
            "这是临时统计，不写入正式运行记录。点「导出统计」保存需要的表，再返回语料库。",
            Task::ExportQuick,
        )
    } else if s.project().is_none_or(|p| p.latest().is_none()) {
        (
            "目前没有正式运行可导出。先准备语料和流程，按 F5 完成一次运行。",
            Task::Check,
        )
    } else if s.page == Page::History {
        (
            "选中历史运行再导出，确保用到当时的表。选 CSV 或 Excel 看完整数据。",
            Task::ExportHistory,
        )
    } else {
        (
            "正式运行已保存在「运行记录」。如需另存文件，点「导出结果」，选 CSV 或 Excel，文件写入项目的 exports 目录。",
            Task::Export,
        )
    };
    Answer::new("选择导出范围", body).suggest(s, task)
}

fn selected(s: &Studio, page: Page) -> Option<std::borrow::Cow<'_, Value>> {
    if s.page != page
        || s.grid.job.is_some()
        || (page == Page::Results && s.analysis.loading.is_some())
    {
        return None;
    }
    s.selected()
}

fn frequency_row(row: &Value) -> Option<String> {
    let term = field(row, "term").trim();
    let tf = row["tf"].as_u64()?;
    let df = row["df"].as_u64()?;
    (!term.is_empty() && tf >= df && df > 0).then(|| {
        format!(
            "「{}」共出现 {tf} 次，分布在 {df} 篇文档中。",
            clip(term, 18)
        )
    })
}

fn selected_result(s: &Studio) -> Option<std::borrow::Cow<'_, Value>> {
    if s.analysis.evidence.is_some() || s.analysis.comparison.is_some() {
        return None;
    }
    selected(s, Page::Results)
}

fn frequency(s: &Studio) -> Answer {
    let actual = selected_result(s)
        .filter(|_| result_base(&s.analysis.key) == "frequency_table")
        .and_then(|r| frequency_row(&r));
    let task = if actual.is_some() && Task::Evidence.blocked(s).is_none() {
        Task::Evidence
    } else {
        Task::HowReading
    };
    let example = actual.unwrap_or_else(|| {
        "例如，一个词在甲文出现 3 次、乙文出现 1 次，词频是 4，文档频次是 2。".into()
    });
    Answer::new(
        "词频和文档频次",
        format!("词频统计出现的总次数。文档频次统计有几篇文档含这个词，同篇只算一次。{example}"),
    )
    .suggest(s, task)
}

fn metric(s: &Studio, query: &str) -> Option<Answer> {
    let key = result_base(&s.analysis.key);
    let (table, col, title, body) = if query.contains("篇均频次") {
        (
            "frequency_table",
            "avg_per_doc",
            "篇均频次",
            "用总词频除以出现过该词的文档篇数。值越高，说明含这个词的文章平均提到它的次数越多。",
        )
    } else if query.contains("占比") {
        if query.contains("年度") || key == "term_year_table" {
            (
                "term_year_table",
                "ratio_in_year",
                "年度占比",
                "用年度词频除以该年的词项总数。比较不同年份时，还要检查每年收录的文档量。",
            )
        } else if query.contains("词频") || key == "frequency_table" {
            (
                "frequency_table",
                "ratio",
                "词频占比",
                "用该词的词频除以统计输入的词项总数。截取前几行或筛选后，可见行的占比之和可能小于 100%。",
            )
        } else {
            return None;
        }
    } else {
        return None;
    };
    let example = selected_result(s)
        .filter(|_| key == table)
        .and_then(|r| {
            let value = r[col].as_f64()?;
            let term = field(&r, "term").trim();
            if term.is_empty() || value < 0.0 {
                return None;
            }
            let display = if col == "avg_per_doc" {
                format!("{value:.2} 次")
            } else if value <= 1.0 {
                format!("{:.2}%", 100.0 * value)
            } else {
                return None;
            };
            Some(format!("所选行「{}」为 {display}。", clip(term, 14)))
        })
        .unwrap_or_default();
    Some(Answer::new(title, format!("{body}{example}")).suggest(s, Task::HowReading))
}

fn row_meaning(key: &str, row: &Value) -> Option<String> {
    let term = |k| {
        let t = field(row, k).trim();
        (!t.is_empty()).then(|| clip(t, 16))
    };
    Some(match result_base(key) {
        "frequency_table" => format!("{}同一篇里多次出现只算一篇。", frequency_row(row)?),
        "cooccurrence_table" => format!(
            "「{}」和「{}」共现 {} 次。一篇内可能多次命中。核对共现窗口和上下文再判断关系。",
            term("term_a")?,
            term("term_b")?,
            row["cooccurrence_count"].as_u64()?
        ),
        "institution_keyword_cooccurrence" => {
            let time = row["year"]
                .as_i64()
                .map_or(String::new(), |year| format!("{year} 年，"));
            format!(
                "{time}「{}」与关键词「{}」共现 {} 次。可到关键词表查看单篇来源。",
                term("institution")?,
                term("keyword")?,
                row["cooccurrence_count"].as_u64()?
            )
        }
        "keyword_result" => format!(
            "「{}」是{}关键词。得分用于同一算法和范围内的排序，不能直接当作原文出现次数。",
            term("keyword")?,
            results::metric_label(key, "scope", field(row, "scope"))?
        ),
        "term_document_table" => format!(
            "「{}」在文档「{}」中出现 {} 次。可查原文核对具体用法。",
            term("term")?,
            term("doc_id")?,
            row["term_count_in_doc"].as_u64()?
        ),
        "term_year_table" => {
            let tf = row["tf_in_year"].as_u64()?;
            let df = row["df_in_year"].as_u64()?;
            if tf < df {
                return None;
            }
            format!(
                "{} 年，「{}」共出现 {tf} 次，涉及 {df} 篇文档。跨年比较还要看各年的文档量和年度占比。",
                row["year"].as_i64()?,
                term("term")?
            )
        }
        "similarity_table" => format!(
            "文档「{}」和「{}」的{}相似度为 {:.3}。请在相同方法和处理条件下比较，回到原文核对相似之处。",
            term("doc_id_a")?,
            term("doc_id_b")?,
            results::metric_label(key, "similarity_method", field(row, "similarity_method"))?,
            row["similarity"].as_f64()?
        ),
        "filtered_documents" => format!(
            "这是「{}」经处理后保留的词。请对照原文和规则命中记录核对分词。",
            term("doc_id")?
        ),
        "audit_table" => {
            "这一行记录了规则的命中情况。核对词条、来源与处理结果，再决定是否调整词表。".into()
        }
        _ => return None,
    })
}

fn count_change(row: &Value) -> Option<String> {
    let left = row["left_count"].as_i64()?;
    let right = row["right_count"].as_i64()?;
    let delta = row["count_delta"].as_i64()?;
    (right.checked_sub(left) == Some(delta))
        .then(|| format!("所选行左表为 {left}，右表为 {right}，变化量为 {delta:+}。"))
}

fn figure(s: &Studio) -> Option<Answer> {
    let key = result_base(&s.analysis.key);
    let meaning = match key {
        "curve_plot" => {
            "沿阈值逐步看正类命中和误报。每个点的计数为累计值，回查记录只列到这一步新加入的对象。"
        }
        "trend_plot" => {
            "沿横轴读同一系列。空档、补零和实测零的含义不同，先看缺失标记。筛选后保留原刻度，去掉的点处会断线。"
        }
        "scatter_plot" => {
            "一点代表一条记录。筛选保留原坐标和点大小。投影中的距离只能帮助找线索，先核对原记录和分组。"
        }
        "heatmap_plot"
            if s.cell(0, "view_spec")
                .as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .is_some_and(|v| v["mode"] == "standardized") =>
        {
            "每一格是换算后的数值。n 是组内有效行数。先查所选格的原值，再选「组内有效记录」核对计算范围。"
        }
        "heatmap_plot" => {
            "每格表示行与列交叉处的值。斜纹可能表示缺值或无法计算，点选有记录的格子查看原因。"
        }
        "value_plot" => "比较同一单位下的柱高。堆叠时每段代表各自的量，整柱是合计。",
        "distribution_plot" => "直方图比较各区间的条数。箱内的线是中位数，箱体跨越中间一半数据。",
        "network_plot"
            if s.cell(0, "source_group")
                .as_str()
                .is_some_and(|g| !g.is_empty()) =>
        {
            "连线表示表中的关系。数字和颜色区分组别。点边上的圆点核对来源，再选「查看两端的顶点属性」核对组别。"
        }
        "network_plot" => "连线表示表里的关系。位置由布局或指定坐标决定，靠近不一定有连边。",
        "flow_plot" => "沿起点读到终点。带宽表示连接量，未经时间核实不能解读为演变。",
        "term_cloud" => {
            "大字表示所选权重较高，位置只为排版。筛选保留原图位置。没排进去的词仍在表里，可看排版状态和原因。"
        }
        "term_ranking" => "条长取决于所选权重。词频数出现次数，文档频率数覆盖篇数。",
        _ => return None,
    };
    let action = if s.can_trace() {
        "按住 Ctrl 点选多项，按 Shift 点对角标记可框选。Ctrl+Shift+E 核对来源。"
    } else if s.showing_chart() {
        "单击标记选中记录，双击追溯来源。"
    } else {
        "选一行，按 Ctrl+Shift+E 追溯来源。"
    };
    Some(Answer::new(
        s.result_title(&s.analysis.key),
        format!("{meaning}{action}"),
    ))
}
fn result(s: &Studio) -> Answer {
    if s.page != Page::Results {
        return Answer::new(
            "先看分析结果表",
            "选一张结果表，再单击要了解的行。词频、共现和关键词表可用 Ctrl+E 回到原文。",
        )
        .suggest(
            s,
            if s.result_choices().is_empty() {
                Task::Check
            } else {
                Task::ChooseResult
            },
        );
    }
    if s.analysis.loading.is_some() || s.grid.job.is_some() {
        return Answer::new(
            "结果正在更新",
            "等表格完成加载和筛选后，选一行查看对应的统计含义。",
        );
    }
    if let Some(view) = &s.analysis.evidence {
        return Answer::new(
            "原文与分词语境",
            format!(
                "当前命中 {} 篇，共 {} 次。上下键切换文档，左右键切换命中，按 Enter 核对原文。",
                view.data.documents.len(),
                view.data.occurrences
            ),
        )
        .suggest(s, Task::EvidenceText);
    }
    if s.analysis.comparison.is_some() {
        let counts = selected(s, Page::Results)
            .and_then(|row| count_change(&row))
            .unwrap_or_default();
        return Answer::new(
            "比较两个分支",
            format!("{counts}差值按右表减左表计算。先检查两边的输入和参数，再判断哪些词新增、减少或只出现在一边。"),
        )
        .suggest(s, Task::CompareSources);
    }
    let key = &s.analysis.key;
    if key.is_empty() || s.record_count() == 0 {
        return Answer::new("当前表没有记录","先确认选择了正确的输出，再核对文档范围、最小词长和最小词频。只有单字时可尝试把最小词长降到 1。").suggest(s,Task::Check);
    }
    if let Some(hint) = figure(s) {
        return hint;
    }
    let title = clip(results::result_name(result_base(key)), 22);
    let Some(row) = selected(s, Page::Results) else {
        return Answer::new(
            title,
            "先清除不需要的筛选，再选中一行查看完整字段。图表随当前可见数据变化。",
        )
        .suggest(s, Task::ChooseResult);
    };
    let body = row_meaning(key, &row).unwrap_or_else(|| {
        format!(
            "当前显示 {} 行。双击所选行看完整字段，检查对象、单位和统计范围后再比较。",
            s.grid.items.visible.len()
        )
    });
    let task = if Task::Evidence.blocked(s).is_none() {
        Task::Evidence
    } else {
        Task::ResultRow
    };
    Answer::new(title, body).suggest(s, task)
}

fn compare(s: &Studio) -> Answer {
    let n = s.project().map_or(0, |p| p.run_history.len());
    let (body, task) = if n < 2 {
        (
            "需要两次正式运行。先运行基准流程，再只改一个参数重跑，方便解释差异。",
            Task::Check,
        )
    } else {
        (
            "在运行记录选基准和对照，变化量用对照减基准。先看处理篇数是否一致，再核对参数和结果行数。",
            Task::CompareRuns,
        )
    };
    Answer::new("比较两次运行", format!("已记录 {n} 次运行。{body}")).suggest(s, task)
}

fn history(s: &Studio) -> Answer {
    if let Some(row) = selected(s, Page::History) {
        match s.history.tab {
            1 => {
                let label=clip(field(&row,"label"),22);
                let state=results::status(field(&row,"status"));
                let output=clip(field(&row,"output_summary"),45);
                return Answer::new(format!("历史节点 · {label}"),format!("状态为{state}。{output} 查看端口和样例，可判断这一步是否输出了预期的内容。")).suggest(s,Task::RunNodeInfo);
            }
            2 => return Answer::new(
                "运行日志",
                format!("这条日志由「{}」阶段记录，级别为「{}」。打开详情核对完整信息，再结合前后步骤排查。",clip(field(&row,"step"),24),clip(field(&row,"level"),12)),
            ).suggest(s,Task::LogRow),
            3 => {
                let count=row["row_count"].as_u64().map_or(String::new(),|n|format!("共 {n} 行。"));
                return Answer::new(format!("历史产物 · {}",clip(field(&row,"node_id"),16)),format!("{count}这里保留了当时节点的输出。先预览样例，需要核对整张表时再加载完整数据。"))
                    .suggest(s,Task::PreviewArtifact);
            }
            4 => return Answer::new("历史数据行","这是当时运行保存的数据。打开完整记录核对字段值，和当前工作流比较前先核对参数与输入是否一致。").suggest(s,Task::ArtifactRow),
            _=>{}
        }
    }
    let Some(run) = s.project().and_then(|p| p.run_history.get(s.history.index)) else {
        return compare(s);
    };
    let n = run["processed_document_count"]
        .as_u64()
        .map_or(String::new(), |n| format!("处理了 {n} 篇文档。"));
    Answer::new(
        format!("第 {} 次运行", s.history.index + 1),
        format!(
            "「{}」{}查看执行计划和节点产物，可核对当次输入、参数与输出。",
            clip(field(run, "workflow_name"), 19),
            n
        ),
    )
    .suggest(s, Task::RunInfo)
}

pub(crate) fn context(s: &Studio) -> Answer {
    if let Some(editor) = &s.editor {
        return form_info(&editor.form, "", |key| editor.orb_explain(key));
    }
    match s.page {
        Page::Projects => {
            let n = s.ws.recent_projects.len();
            Answer::new(
                "全部项目",
                format!("这里管理 {n} 个项目。点「进入」继续已有工作，或从空白练习。每个项目分别保存文档、词表、流程和结果。"),
            )
            .suggest(s, if n==0 {Task::NewProject} else {Task::OpenProject})
        }
        Page::Overview => project(s),
        Page::Corpus if s.import.active => preview(s),
        Page::Corpus => {
            if let Some(row) = selected(s, Page::Corpus) {
                Answer::new(
                    clip(field(&row, "title"),25),
                    format!(
                        "项目有 {} 篇，当前列表有 {} 篇。{}",
                        s.ws.corpus.len(), s.grid.items.visible.len(),
                        if s.can_trace(){"按 Ctrl+Shift+E 查看文档去向。选一次运行，核对归档正文和关联行。"}else{"核对所选文档的正文、年份和机构。快速统计使用当前筛选范围。"}
                    ),
                ).suggest(s, Task::DocumentInfo)
            } else if s.ws.corpus.is_empty() {
                project(s)
            } else {
                Answer::new(
                    "语料库",
                    "这里核对文档和元数据。没有匹配时，先检查搜索词和语料范围。",
                ).suggest(s, Task::AllDocuments)
            }
        }
        Page::Dictionary => dictionary(s),
        Page::Workflow => node(s,""),
        Page::Results => result(s),
        Page::History => history(s),
        Page::Reviews => {
            if let Some(row) = selected(s, Page::Reviews) {
                Answer::new(
                    clip(field(&row, "title"),24),
                    format!(
                        "{}，状态为{}。先核对修改建议与证据，再决定是否采纳。",
                        crate::research::review_label(field(&row,"review_type")),
                        results::status(field(&row,"status"))
                    ),
                ).suggest(s, Task::ReviewInfo)
            } else {
                Answer::new(
                    "复核队列",
                    "记录待核实的词条、机构或文档修订建议。可从分析结果提交一条记录，随后逐条核对。",
                ).suggest(s, Task::NewReview)
            }
        }
        Page::Experiments => {
            if let Some(row)=selected(s, Page::Experiments) {
                let n = rows(&row["variant_matrix"]).len();
                Answer::new(
                    clip(field(&row, "name"),24),
                    format!("已有 {n} 组参数。保持输入和其他条件一致，比较各组的结果与耗时。"),
                ).suggest(s,Task::EditExperiment)
            } else {
                Answer::new(
                    "对照实验",
                    "用同一工作流试验不同参数，例如比较最小词长为 1 和 2 时的结果。先保存工作流，再新建实验。",
                ).suggest(s,Task::NewExperiment)
            }
        }
        Page::Models => models(s),
        Page::Settings => Answer::new(
            "本机设置",
            "在「本机计算」里选默认推理引擎、线程数和运行方式。这里也能调整界面与内存预留，查看工作区、插件和快捷键。按 F1 打开离线指南。",
        ).suggest(s,Task::Shortcuts),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn figure_help_keeps_direct_commands_and_general_chart_questions_separate() {
        assert!(asks_for_comparison("为什么这个词被过滤掉了"));
        assert!(!asks_for_comparison("过滤词项"));
        assert!(asks_for_profile("怎么查某一列的缺失率？"));
        assert!(!asks_for_profile("添加处理缺失值"));
        assert!(!asks_for_profile("列统计"));
        assert!(asks_for_figure("已有词频表怎么做词云？"));
        assert!(asks_for_figure("排行图的权重选哪列"));
        assert!(!asks_for_figure("添加词云图"));
        assert!(!asks_for_figure("如何保存当前图？"));
    }
    #[test]
    fn mapping_distinguishes_detected_aliases_from_the_template() {
        let sample = json!({"examples":[{"text_sources":[]},{"text_sources":["title","text"]}]});
        let text = preview_columns(&sample, "title → abstract");
        assert!(text.contains("预览实际列为「title → text」"));
        assert!(text.contains("模板为「title → abstract」"));
        assert!(!preview_columns(&sample, "title → text").contains("模板"));
        assert!(!preview_columns(&json!({}), "abstract").contains("实际列"));
    }

    #[test]
    fn questions_route_to_the_expected_read_only_explanation() {
        use Question::*;
        for (q, want) in [
            ("这页能做什么？", Here),
            ("下一步", Next),
            ("接下来", Next),
            ("下一步？", Next),
            ("下一步做什么", Next),
            ("当前是什么环境", Environment),
            ("当前项目有多少篇文档", Project),
            ("这个节点有什么用", Node),
            ("为什么不能运行", Run),
            ("为什么不能导出", Export),
            ("上次导出的文件保存到哪了", ExportLocation),
            ("词频和文档频次有什么区别？", Frequency),
            ("TF 与 DF 有何不同", Frequency),
            ("这个结果怎么看", Result),
            ("篇均频次是什么意思", Result),
            ("需要下载模型吗", Models),
            ("用 Vulkan GPU 要不要下载加速包？", Inference),
            ("推理引擎怎么选", Inference),
            ("在哪儿切换运算引擎啊", Inference),
            ("我在哪里切换计算引擎？", Inference),
            ("帮我把推理后端设为 Vulkan", Inference),
            ("切换引擎", Inference),
            ("GPU", Inference),
            ("Vulkan", Inference),
            ("切换运算引擎会影响词频统计吗？", Inference),
            ("如何验证计算引擎实际生效？", InferenceAudit),
            ("怎么知道显卡实际用上了？", InferenceAudit),
            ("怎样离线使用", Models),
            ("如何拼接正文", Mapping),
            ("为什么跳过了几行", Skipped),
            ("如何分析自己的资料", Personal),
            ("这个按钮有什么用", Control),
            ("最小词频是什么意思", Catalog),
            ("共现窗口是什么意思", Catalog),
            ("如何保护短语", Help(Task::Phrases)),
            ("这个词来自哪些文章", Help(Task::Evidence)),
            ("如何比较两次运行", Compare),
        ] {
            assert_eq!(question(q), Some(want), "{q}");
        }
    }

    #[test]
    fn settings_distinguish_navigation_from_advice_and_manual_confirmation() {
        use Question::Help;
        for q in [
            "怎么设置内存预留？",
            "怎样设置线程数",
            "预留内存在哪里设置",
            "带我去设置主题",
        ] {
            assert_eq!(question(q), None, "send {q} to the control picker");
        }
        for (q, task) in [
            ("帮我把线程数设为 8", Task::Threads),
            ("设置计算线程数为 4", Task::Threads),
            ("给系统预留的内存改为 2.5 GiB", Task::ReserveMemory),
            ("请把主题设置为深色", Task::Theme),
            ("内存预留多少合适", Task::HowMemory),
            ("预留多少合适", Task::HowMemory),
            ("预留内存设为多少？", Task::HowMemory),
        ] {
            assert_eq!(question(q), Some(Help(task)), "{q}");
        }
        assert_eq!(question("帮我把最低词频设置为 3"), None);
        assert_eq!(question("不要帮我调整线程数"), None);
    }

    #[test]
    fn commands_and_prefills_always_go_to_the_existing_dispatcher() {
        for task in super::super::tasks::TASKS {
            assert_eq!(question(task.title()), None, "{}", task.title());
        }
        for command in [
            "快速统计",
            "导出结果？",
            "导出最近一次运行",
            "最小词频",
            "共现窗口 3",
            "把最小词频改为 3？",
            "请把最小词长设置为 1",
            "共现窗口=2",
            "最小词频设为多少？",
            "能不能帮我运行",
            "请打开当前项目好吗",
            "能不能删除这个项目",
            "确认导入吗",
            "定位当前项目的词表在哪",
            "取消导出吗",
            "移除模型可以吗",
            "清空词表吗",
            "打开设置",
            "咨询 · 词表为什么没有命中",
            "",
        ] {
            assert_eq!(question(command), None, "{command}");
        }
    }

    #[test]
    fn catalog_answers_disambiguate_selected_nodes_and_never_echo_free_text() {
        let mut source: Value =
            serde_json::from_str(include_str!("../../../../resources/native-catalog.json"))
                .unwrap();
        let entries: Vec<CatalogEntry> =
            serde_json::from_value(source["node_definitions"].take()).unwrap();
        let (d, p) = parameter(&entries, None, "过滤词项的最小词频是什么意思").unwrap();
        assert_eq!(d.kind, "filter_terms");
        assert_eq!(p.param_id, "min_term_frequency");
        assert!(param_explanation(p, Some(&json!(7))).contains("草稿中为 7"));
        assert!(!param_explanation(p, None).contains("草稿中为"));
        let mut other = d.clone();
        other.kind = "test_other".into();
        other.title = "另一个节点".into();
        let repeated = [d.clone(), other];
        assert!(parameter(&repeated, None, "最小词频是多少").is_none());
        let (selected, _) = parameter(&repeated, Some("filter_terms"), "最小词频是多少").unwrap();
        assert_eq!(selected.kind, "filter_terms");
        let (named, _) = parameter(
            &repeated,
            Some("filter_terms"),
            "另一个节点的最小词频是多少",
        )
        .unwrap();
        assert_eq!(named.kind, "test_other");
        let mut option = p.clone();
        option.kind = "enum".into();
        option.options = vec![json!({"value":"feature","label":"特征词"})];
        assert_eq!(
            param_value(&option, &json!("feature")).as_deref(),
            Some("特征词")
        );
        assert!(param_value(&option, &json!("unknown")).is_none());
        option.kind = "text".into();
        assert!(param_value(&option, &json!("private-input")).is_none());
    }

    #[test]
    fn controls_use_the_current_page_and_visible_form_hints_only() {
        let q = "快速统计当前列表按钮有什么用";
        assert_eq!(named_control(Page::Corpus, q), Some(Task::Quick));
        assert_ne!(named_control(Page::Settings, q), Some(Task::Quick));
        let form = crate::Form::new(
            "映射",
            vec![crate::Item::line("title", "标题", "private-input").hint("选择原始列")],
        );
        let info = form_info(&form, "标题这个字段是什么意思", |key| {
            assert_eq!(key, "title");
            Some(("标题".into(), "选择原始列".into()))
        });
        assert_eq!(info.body, "选择原始列");
        assert!(!info.body.contains("private-input"));
        assert!(info.next.is_none());
        let hidden = form_info(&form, "标题这个字段是什么意思", |_| None);
        assert_eq!(hidden.title, "映射");
        assert!(!hidden.body.contains("选择原始列"));
    }

    #[test]
    fn selected_rows_use_the_exact_table_schema_including_repeated_branches() {
        let row = json!({"term":"轨道交通","tf":13,"df":4});
        let text = row_meaning("frequency_table__2", &row).unwrap();
        assert!(text.contains("轨道交通") && text.contains("13 次") && text.contains("4 篇"));
        assert!(row_meaning("other_table", &row).is_none());
        assert!(frequency_row(&json!({"term":"甲","tf":2,"df":3})).is_none());
        assert!(frequency_row(&json!({"term":"  ","tf":2,"df":1})).is_none());
        assert!(row_meaning("keyword_result", &json!({"keyword":"甲"})).is_none());
        assert!(
            row_meaning(
                "cooccurrence_table",
                &json!({"term_a":"甲","cooccurrence_count":2})
            )
            .is_none()
        );
        let year = json!({"term":"网络","year":2024,"tf_in_year":8,"df_in_year":3});
        assert!(
            row_meaning("term_year_table", &year)
                .unwrap()
                .contains("2024 年")
        );
        let pair = json!({"term_a":"维修","term_b":"网络","cooccurrence_count":27});
        assert!(
            row_meaning("cooccurrence_table", &pair)
                .unwrap()
                .contains("共现 27 次")
        );
        let inst =
            json!({"institution":"学院","year":2022,"keyword":"雨水花园","cooccurrence_count":2});
        assert!(
            row_meaning("institution_keyword_cooccurrence", &inst)
                .unwrap()
                .contains("雨水花园")
        );
        let keyword = json!({"keyword":"甲","scope":"doc"});
        assert!(
            row_meaning("keyword_result", &keyword)
                .unwrap()
                .contains("单篇")
        );
        let pair =
            json!({"doc_id_a":"a","doc_id_b":"b","similarity_method":"jaccard","similarity":0.43});
        assert!(
            row_meaning("similarity_table", &pair)
                .unwrap()
                .contains("Jaccard")
        );
    }

    #[test]
    fn a_missing_or_inconsistent_count_is_not_a_change_of_zero() {
        let diff = json!({"left_count":12,"right_count":3,"count_delta":-9});
        assert!(count_change(&diff).unwrap().contains("-9"));
        assert!(count_change(&json!({"left_count":2,"right_count":1,"count_delta":1})).is_none());
        assert!(
            count_change(&json!({"left_count":null,"right_count":3,"count_delta":3})).is_none()
        );
    }
}
