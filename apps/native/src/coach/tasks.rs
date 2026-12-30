//! Searchable actions use the same entry points as the page controls. In
//! particular, a selection belongs to its page, not just to a row number.
use crate::{
    Context, Form, Item, Op, Page, Question, Studio, Window, corpus::Scope, field, json, overview,
    reset, results, rows, shell::Confirm, string, table::Changes,
};
use textflow_models::{State, model};

pub(crate) const BGE: &str = "bge-small-zh-v1.5";
pub(crate) const ACCELERATOR: &str = "ort-directml-x64";

// Keep the search index, the manual steps and the exhaustive dispatcher tied
// to the same discriminants. No translated label is ever used as a command.
macro_rules! tasks {
    ($($page:ident { $($task:ident ($title:literal, $aliases:literal, $how:literal);)+ })+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Task { $($($task,)+)+ }
        pub(crate) const TASKS: &[Task] = &[$($(Task::$task,)+)+];
        impl Task {
            pub(crate) fn title(self) -> &'static str {
                match self { $($(Self::$task => $title,)+)+ }
            }
            pub(crate) fn aliases(self) -> &'static str {
                match self { $($(Self::$task => $aliases,)+)+ }
            }
            pub(crate) fn how(self) -> &'static str {
                match self { $($(Self::$task => $how,)+)+ }
            }
            pub(crate) fn page(self) -> Page {
                match self { $($(Self::$task => Page::$page,)+)+ }
            }
        }
    }
}

tasks! {
    Projects {
        Practice("从空白开始练习", "操作精灵 教学 新手 入门 自己动手 引导 真实案例 退货 法条 消费者权益保护法 手动搭建 F2",
            "在精灵球点「选择练习」。选「查法条里的“退货”」用原文核对词频，或选「从头搭一个工作流」自己导入、连线和运行。");
        NewProject("新建项目", "空白 创建 自己的数据 开始 Ctrl+N new project",
            "按 Ctrl+N，输入名称，点「创建项目」进入空语料库。需要预设时勾选「加入基础工作流和内置词表」。");
        PaperLesson("参考流程 · 论文词频", "示例 教学 NASA NTRS 光学 会议论文 题名 词频 文档频次",
            "进入论文项目，在「语料库」选读一个标题。按 F5 运行，到「分析结果」核对同一个词出现几次、分布在几篇论文中。");
        PatentLesson("参考流程 · 专利共现", "示例 教学 NASA NTRS 光学 专利 标题 词对 窗口",
            "进入专利项目，在「语料库」找同一个标题里的两个词。按 F5 运行，到「分析结果」核对这两个词一起出现了几次。");
        MixedLesson("参考流程 · 机构关键词", "示例 教学 NASA NTRS 光学 论文 专利 融合 机构 分析",
            "进入融合项目，在「语料库」核对标题、机构和年份。按 F5 运行，到「分析结果」按机构和年份查看关键词。");
        FromTemplate("从模板创建项目", "复用 配置 预设 template",
            "点「从模板创建」，选模板后点「下一步」，命名并创建。新项目复用配置，语料和历史为空。");
        SaveTemplate("把当前项目保存为模板", "复用 导入配置 词表 流程 template",
            "在当前项目卡片点「保存为模板」，输入名称并保存，之后可从模板创建新项目。");
        Duplicate("复制当前项目", "副本 另存 克隆 copy duplicate",
            "在当前项目卡片点「复制项目」，核对副本名称后点「创建副本」，可在副本里尝试修改。");
        Backup("导出当前项目包", "备份 打包 迁移 tfproj backup",
            "在当前项目卡片点「导出项目包」，选择保存位置，生成可在另一台电脑导入的 .tfproj 文件。");
        Restore("导入项目包", "还原 恢复 备份 tfproj restore",
            "点「导入项目包」，选择保存的 .tfproj 文件。导入成功后核对项目名称和文档数。");
        Migrate("迁移旧项目", "旧版 历史 兼容 project.json zip migration",
            "点「迁移旧项目」，选择 project.json 或旧项目包。核对范围后创建迁移副本，查看不支持的节点。");
        ProjectFolder("打开当前项目目录", "文件夹 路径 本地 存放位置 folder",
            "在标有「当前」的项目卡片点「打开项目目录」，在系统文件管理器查看项目文件和导出目录。");
        ProjectWarnings("查看项目读取提示", "项目打不开 索引失败 错误 查看原因",
            "在「全部项目」的读取提示旁点「查看原因」，查看工作区索引报告的路径和具体问题。");
        DeleteProject("确认是否删除当前项目", "移除 整个项目 删除本地项目 清空",
            "建议先导出备份。点当前卡片的「删除项目」，核对项目名称后再决定，确认会永久删除项目及其数据。");
        OpenProject("选择已有项目并打开", "切换项目 最近项目 打开项目 进入项目",
            "在「全部项目」核对项目名和文档数，点相应项目的「进入」打开概览。");
    }
    Overview {
        ProjectInfo("查看项目详情", "编号 保存位置 文档数量 目标 路径",
            "点「项目详情」，查看当前工作流、文档数、运行次数和本机路径，确认打开了正确的项目。");
        EditProject("修改项目名称和备注", "重命名 研究目标 项目设置 rename",
            "点「编辑项目」，修改名称或研究目标与备注，点「保存」后在项目列表核对新名称。");
        MissingYear("筛选年份缺失或无效的文档", "字段完整度 年份 空值 日期 检查",
            "在「字段完整度」点有缺失的「年份」，语料库会列出相关文档。双击文档可补填年份。");
        MissingInstitution("筛选缺少机构的文档", "单位 机构空值 补全 作者 字段完整度",
            "在「字段完整度」点有缺失的「机构」，到语料库核对记录，双击文档可补填机构。");
        MissingTitle("筛选标题缺失的文档", "题名 空白 字段完整度 补齐",
            "在「字段完整度」点有缺失的「标题」，到语料库核对原文，双击文档可补填题名。");
        MissingBody("筛选缺少正文的文档", "空文本 字段完整度 缺失 补齐",
            "在「字段完整度」点有缺失的「正文」，查看没有正文的记录，检查导入映射或双击补填。");
        MissingSource("筛选来源缺失的文档", "期刊 来源字段 补齐 元数据",
            "在「字段完整度」点有缺失的「来源」，到语料库查看记录，双击文档可补填来源。");
        LessonResult("回看当前参考流程结果", "教学 示例 目标表 查看结果",
            "运行参考项目后，到「分析结果」选精灵球提示的表，先确认运行时间和表名，再读具体行。");
        ReadTutorial("选读参考项目标题", "读原文 题名 公开语料 教学 示例 NTRS",
            "进入参考项目，在「语料库」选中文档，点「全部字段」核对英文标题和来源，按 Esc 返回。");
        TuneTutorial("调整参考流程参数", "改参数 示例 教学 试一试",
            "在「工作流」双击精灵球指出的节点。只改一个参数，点「应用修改」后按 F5 再次运行。");
        CompareTutorial("查看参考项目两次运行的变化", "看变化 示例 对比参数 教学",
            "在「运行记录」选中最新一次运行，点「对比」。核对基准和对照的时间顺序，确认后看同一行的变化。");
    }
    Corpus {
        ImportCorpus("导入语料", "选择文件 数据 导入文本 批量 CSV TSV TXT Excel XLS XLSX JSON JSONL Ctrl+I",
            "按 Ctrl+I 选择一个或多个文件，在预览中核对正文和元数据，点「确认导入」后查看新增文档。");
        SourceProfile("切换导入来源类型", "来源配置 字段预设 WoS IncoPat 论文 专利 来源模板",
            "在导入预览的「来源」中选择适合文件的预设。切换会替换当前字段映射，预览刷新后再检查正文。");
        PreviewFile("切换预览的文件", "多文件 切换文件 批量 逐个核对 导入预览",
            "一次选入多份文件后，在预览的「文件」列表选择要核对的一份，检查其列名和示例正文。");
        Reinspect("重新读取失效的导入预览", "源文件变化 预览失败 刷新 重新预览",
            "预览失效后点「重新预览」，按当前配置再次读取所选文件。核对更新后的文档数量和正文。");
        RepairImport("定位读取失败的文件", "修正读取 错误文件 乱码 列错位",
            "预览提示读取失败时点「修正读取」，检查首个报错文件的读取设置，调整后重新预览。");
        Mapping("设置字段映射与正文拼接", "多列 合并 标题 摘要 关键词 元数据 映射 正文列",
            "在导入预览点「字段映射与正文」，按拼接顺序每行写一个列名，选好元数据列后点「更新预览」。");
        ReaderOptions("调整文件读取设置", "乱码 编码 分隔符 表头 Excel 工作表 CSV GB18030",
            "在预览中选文件，点「读取设置」，调整编码、分隔符或工作表等选项，点「重新预览」核对首行。");
        LoadMapping("载入导入模板或规格", "复用配置 导入映射 读取 预览",
            "预览时点「载入导入模板或规格」，选通用模板或项目配置，点「加载并预览」检查正文。");
        SaveMapping("保存通用导入模板", "通用 字段映射 跨项目 导入配置",
            "预览时点「保存为通用导入模板」，命名并保存，其他项目导入同类文件时也能复用。");
        SaveSpec("保存项目导入规格", "当前项目 去重 规格 映射 本项目",
            "预览时点「保存项目导入规格」，填名称并保存，保留本项目的映射、拼接方式和去重规则。");
        Skipped("检查导入时跳过的记录", "重复 去重 空白 正文缺失 导入失败 原因 错误",
            "导入后在跳过记录提示旁点「查看原因」，核对前十条问题的文件名、行号和缺失字段。");
        NewDocument("新建文档", "手动 输入 录入 粘贴 添加 文本 document",
            "点「新建文档」，至少填标题和正文，再点「保存文档」。回到语料库核对增加的记录。");
        EditDocument("编辑选中文档", "修改 正文 年份 作者 机构 字段 元数据",
            "在语料库双击要修改的文档，编辑字段后点「保存文档」。重新运行工作流后，结果才会更新。");
        DocumentInfo("查看文档全部字段", "文档编号 doc_id 原文 详情 元数据",
            "选中文档，点列表下方「全部字段」，核对文档编号、原始正文和导入的元数据。");
        CopyText("复制选中文档正文", "原始文本 剪贴板 复制原文",
            "在语料库选中文档，点列表下方「复制正文」，把当前文档的原始正文放入系统剪贴板。");
        PreviewDocument("切换文档预览", "查看原文 侧栏 预览面板 显示文档",
            "选中文档，点「切换文档预览」展开或收起正文预览。窗口较窄时也可双击文档查看原文。");
        DeleteDocument("确认是否删除选中文档", "移除文章 删除语料 记录 单篇",
            "选中文档后点「删除文档」，在确认框中核对标题再决定。删除不会自动更新历史结果。");
        Sources("查看语料资源与来源文件", "源文件 来源 导入历史 路径 读取设置 sources",
            "点「语料资源与来源文件」，核对原文件名、导入时间、记录数，以及已保存的读取设置。");
        AllDocuments("恢复全部语料", "取消筛选 清空搜索 重置 范围 所有文档",
            "在语料库范围中选「全部语料」并清空搜索框，重新看到项目的全部文档，已保存的视图仍保留。");
        ChooseView("按视图、年份或来源筛选语料", "语料范围 切换视图 筛选年份 机构 限定样本",
            "点「语料范围」，选已保存的视图、年份或常见来源，查看匹配文档。切换范围会清空搜索词。");
        SaveView("保存当前语料视图", "筛选 子集 分组 固定文档 年份 视图",
            "筛选文档后点「保存为语料视图」，命名并核对是否固定当前文档，保存后可从范围列表重用。");
        EditView("编辑当前语料视图", "修改视图 机构 标题 年份 条件",
            "从范围列表选择已保存的视图，点「编辑当前视图」，修改名称或匹配条件后点「保存视图」。");
        DeleteView("确认是否删除当前视图", "删除视图 移除视图 筛选条件",
            "选择已保存的视图，点「删除当前视图」，核对后再确认。删除视图只移除筛选条件，保留全部文档。");
        WorkflowScope("把筛选范围设为流程输入", "限定样本 子集 固定当前 全部文档 语料输入",
            "筛选文档后点「设为流程输入」，选固定当前范围或全部文档，点「应用到草稿」，再按 Ctrl+K 核对。");
        Quick("快速统计当前列表", "快速分析 直接运行 试算 词频 关键词 共现 聚类 相似度 不建流程",
            "筛选好语料后点「快速统计」，核对篇数和参数，点「开始统计」。这次结果临时显示，离开前可导出。");
        PasteFiles("粘贴语料文件", "文件管理器 导入 粘贴文件 Ctrl+V 剪贴板",
            "在文件管理器复制语料文件，到语料库按 Ctrl+V，核对预览和正文后再确认导入。");
        DropFiles("拖入语料文件", "导入 拖放 拖拽 文件 拖到这里",
            "在项目语料库把本地文件拖进内容区，松开后检查预览、字段和正文，再确认导入。");
        ConfirmImport("确认导入预览中的文件", "确认导入 追加写入 预览完成",
            "核对预览和正文，点「确认导入」。项目已有文档时，核对项目名称后点「确认追加」。");
        CancelImport("取消导入预览", "返回语料库 退出预览 放弃导入",
            "预览时点「返回语料库」，放弃本次预览和未保存的映射改动，保留原文件和项目语料。");
        SearchCorpus("搜索语料库中的记录", "筛选 查找 Ctrl+F 文档标题 机构 年份",
            "在语料库按 Ctrl+F，输入关键词筛选当前表格中已加载的记录，清空搜索词可恢复列表。");
        SortCorpus("按列排序语料库", "列标题 排序 升序 降序 文档标题 机构 年份",
            "在语料库中点表头按该列排序，再点同一列反转顺序。箭头标出当前排序方向。");
    }
    Dictionary {
        NewSheet("新建词表", "自定义 创建 空白 项目词表 dictionary",
            "点「新建词表」，选类型、填名称并点「创建」。切换到这张项目词表后即可添加词条。");
        Stopwords("管理停用词", "无用词 过滤 高频词 stopwords",
            "在类型中选「停用词」，选择项目词表或新建一张，添加不需要统计的词，运行后核对规则命中。");
        Phrases("设置短语保护", "保留短语 不拆分 分词 保护词 专业术语 phrase",
            "选择「短语保护」，在项目词表中添加要保留的完整短语，运行后到「逐篇分词」检查是否被拆开。");
        Lexicon("维护自定义词典", "新词 分词 专有名词 用户词典 lexicon",
            "选择「自定义词典」，在项目词表中添加专业词，保存后重新运行，到逐篇分词表核对切分。");
        Synonyms("合并同义词", "统一表述 别名 归一化 映射 synonym",
            "选择「同义词」，在项目词表中添加原词和目标词。重新运行后用「规则命中记录」核对替换。");
        NearSynonyms("整理近义词", "同类表述 近义归并 合并 近似词",
            "选择「近义词」，将原词映射到目标词，保存后在启用了相应规则的流程中复算并抽查语境。");
        StandardTerms("统一标准词", "规范词 标准术语 名称 术语表 归并",
            "选择「标准词」，在项目表添加原词和规范后的目标词，运行后查看规则命中记录。");
        Exclusions("管理排除词", "移除 排除词 项目过滤 exclusion",
            "选择「排除词」，将不参与分析的词添加到项目表。启用对应规则后运行，核对过滤结果。");
        Regex("管理正则替换规则", "正则表达式 清洗 模式 删除 文本 regex",
            "选择「正则规则」，在项目词表中填写表达式和替换内容。留空表示删除，运行后抽查命中记录。");
        NewEntry("添加词条", "新增规则 单个词 添加术语",
            "选好词表类型，点「添加词条」，核对写入的项目表，填写原词和必要的目标词后保存。");
        BatchEntries("批量添加词条", "粘贴 Excel 两列 批量词表 多行",
            "选好项目词表后点「批量添加」，每行一个词条，原词与目标词用制表符或 => 分隔，确认后写入。");
        EditEntry("编辑选中词条", "修改规则 启用 停用 目标词 备注",
            "双击可编辑项目词表中的词条，修改内容或启用状态，点「保存词条」后核对列表。");
        EntryInfo("查看选中词条详情", "原词 目标词 规则命中 详情 备注",
            "选中词表中的一行，点「词条详情」，查看原词、目标词及该条规则保存的其他字段。");
        SheetInfo("查看当前词表的版本与来源", "内置词表 信息 词表说明 编号 来源地址",
            "选中词表后点「查看词表说明与来源」，核对名称、编号、版本和来源，便于复核规则。");
        DeleteEntry("确认是否删除选中词条", "删除规则 移除词条 项目词典",
            "选中可编辑项目词表中的词条，点「删除词条」，核对原词后再确认。下次运行才会反映修改。");
        ImportSheet("导入 JSON 词表", "导入词典 导入字典 规则文件 json",
            "选择词表类型后点「导入 JSON 词表」，选择同类型的词表文件，在列表中核对导入的词条。");
        ExportSheet("导出当前词表", "备份 共享 导出词典 json",
            "选择要保留的词表，点「导出当前词表」，确定 JSON 文件的保存位置，供其他项目导入。");
        ChooseSheet("选择同类别下的词表", "切换词表 项目词表 内置词表",
            "在词表中心选定类别，再从「词表」下拉框选择表名，核对该表的来源和词条。");
        ToggleSheet("启用或停用当前词表", "开关 使用词表 禁用词表 停用词表 启用词表",
            "在词表中心选表，核对名称后切换「启用」。再次运行工作流时检查该表是否参与处理。");
        PopulatedSheet("从空词表跳到有词条的表", "查看非空词表 内置数据 词表为空",
            "当前词表为空时，点空白提示下的「查看」加表名，切到同类中词条最多的另一张表。");
        AuditRoute("切换词表的命中来源", "规则命中 上次命中 路径 分支 词表审计",
            "多路径工作流运行后，在词表中心的「命中来源」选一条路径，查看各词条的上次命中。");
        SearchDictionary("搜索词表中的记录", "筛选 查找 Ctrl+F 词条 目标词",
            "在词表按 Ctrl+F，输入关键词筛选当前表格中已加载的记录，清空搜索词可恢复列表。");
        SortDictionary("按列排序词表", "列标题 排序 升序 降序 词条 目标词",
            "在词表中点表头按该列排序，再点同一列反转顺序。箭头标出当前排序方向。");
    }
    Workflow {
        AddNode("添加工作流节点", "流程图 画布 开始 节点库 新增 输入 输出 词云图 排行图 外部表格 数据表输入 映射词项与权重",
            "点「添加节点」，选一个用途，看右边的输入和输出示例。点「添加到画布」后再连线。");
        EditNode("编辑选中节点参数", "双击 参数 配置 改名 跳过 旁路 禁用 启用",
            "双击节点，调整参数或「执行此节点」开关，点「应用修改」写入草稿，按 Ctrl+S 保存。");
        PreviousNode("定位到上一个节点", "上一个步骤 前一个 节点列表 PageUp",
            "在画布按 PageUp，选中节点列表中的上一项并定位。列表顺序可能和上下游关系不同。");
        NextNode("定位到下一个节点", "下一个步骤 后一个 节点列表 PageDown",
            "在画布按 PageDown，定位到节点列表中的下一项。按 Enter 可打开该节点的参数。");
        NodeList("展开或收起节点列表", "节点栏 左侧栏 节点工具 找回节点列表",
            "点画布左侧的「切换节点列表」，展开时可定位选中节点，收起后为画布留出更多空间。");
        MiniMap("显示或隐藏工作流小地图", "导航 缩略图 全局视图 画布",
            "在节点列表点「切换小地图」，用缩略图定位画布中的其他区域。再次点击可隐藏小地图。");
        ZoomIn("放大工作流画布", "放大 加号 缩放 看清节点",
            "点画布底部的「放大」或按加号键，放大当前视野。需要恢复整张图时按 Home。");
        ZoomOut("缩小工作流画布", "缩小 减号 缩放 视觉范围",
            "点画布底部的「缩小」或按减号键，显示更大范围。需要适应整个流程时按 Home。");
        Undo("撤销上一步流程编辑", "撤回 操作回退 恢复误删 Ctrl+Z undo",
            "在工作流按 Ctrl+Z，撤销上一步节点、参数或连线修改。需要还原这一步时按 Ctrl+Y。");
        Redo("重做流程编辑", "恢复上一步 重做 撤销恢复 Ctrl+Y Ctrl+Shift+Z redo",
            "撤销后在工作流按 Ctrl+Y 恢复刚才的编辑。开始新的修改后，原先可重做的步骤会清空。");
        Discard("确认是否放弃未保存的流程修改", "恢复草稿 还原 撤销所有未保存修改",
            "点「撤销所有未保存修改」，确认后恢复到上次保存的流程。只想撤销一步时可改按 Ctrl+Z。");
        DeleteNode("确认是否删除选中节点", "移除步骤 删除节点 Delete",
            "选中节点后按 Delete，在确认框核对节点名。删除也会移除相关连线，保存前可按 Ctrl+Z 撤销。");
        Branch("复制节点做参数对照", "复制分析 对照节点 分支 同一输入 Ctrl+D",
            "选中处理或分析节点，按 Ctrl+D，改一个参数并点「添加对照节点」，保留原路径用于比较。");
        Link("连接选中节点的下游", "连线 接线 端口 连接输入 输出",
            "点右侧输出圆点，再点左侧高亮输入，也能先点输入。按 Esc 取消。也可选上游节点后点「从选中节点连线」。");
        Unlink("查看或断开节点连接", "断开 编辑连线 移除边 删除线",
            "选中节点，点「查看和断开连接」，核对输入和输出。要移除时选择一条线并点「断开所选连接」。");
        Trace("切换上下游路径高亮", "追踪 路径 来源 依赖 高亮 lineage",
            "在画布上选中节点后按 F，查看高亮的上游输入和下游输出，再按 F 可退出高亮。");
        Arrange("按依赖整理画布", "自动排列 布局 对齐 整理 节点位置",
            "在工作流画布按 L，按依赖关系整理节点位置。检查新布局，按 Ctrl+Z 可撤销本次调整。");
        Fit("显示整张工作流", "全图 缩放 找回画布 Home 适应窗口",
            "在工作流画布按 Home，让整张图适应窗口。再从节点列表点选一个节点，可回到局部查看。");
        Semantic("添加语义分析", "向量 嵌入 检索 主题地图 聚类 情感 实体 立场 分类 重排 BGE KeyBERT Vulkan 推理引擎 专用 CPU RTen specialized_gpu",
            "点「语义分析」，选任务后点「下一步」，核对输入和本机模型，再点「添加到工作流」。");
        FlowSettings("设置或复制工作流", "增量运行 完整复算 另存为 切换流程 重命名 缓存",
            "点「工作流与运行方式」，选择流程、另存副本或调整本次会话的增量运行，点「应用」后核对。");
        Check("检查工作流", "预检 预览 运行前 检查报错 校验 计划 Ctrl+K",
            "按 Ctrl+K，核对输入文档数、处理步骤与模型需求。检查未通过时，按提示修改已定位的节点。");
        Save("保存工作流草稿", "保存修改 存盘 Ctrl+S",
            "在工作流点「保存」或按 Ctrl+S，把当前节点、参数与连接写入项目，保存不会启动计算。");
        Run("运行工作流", "开始计算 执行 流程 跑一遍 运行示例 F5",
            "按 F5 运行，未保存的流程改动会先写入项目。完成后查看分析结果，在运行记录核对本次输入。");
        NodeOutput("查看选中节点的产物", "审计 节点输出 历史 样例 端口 耗时 检查器 数据来源 生效参数 草稿",
            "选中节点，点眼睛「节点产物与审计」。运行前核对来源，运行后按编号看输入输出。预览只显示部分行。");
        ResetZoom("恢复画布到原始比例", "缩放复位 重置缩放 100% 原始大小",
            "在工作流画布工具栏点击当前缩放百分比，视图恢复到 100%，节点位置保持不变。");
        MoveNode("移动所选节点", "位置 坐标 拖动节点 调整布局",
            "在工作流画布上拖动节点到新位置，松开后检查连线，按 Ctrl+Z 可撤销移动。");
        PanCanvas("平移工作流画布", "移动画布 方向键 视野 向左 向右",
            "点击工作流画布后按方向键移动视野，节点坐标不变。按 Home 再次查看整张流程。");
    }
    Results {
        ChooseResult("切换要查看的结果表", "切换表格 选表 逐篇分词 规则命中记录 词频 关键词 快速统计",
            "点分析结果上方的「结果表」，选择要看的输出或分支。切换后重新查看表格和可用图表。");
        SourceRun("追溯当前结果的运行记录", "结果来源 复现 运行于 记录编号 日志",
            "在正式结果页面底部点「运行于」开头的时间链接，进入本次运行记录，核对参数和日志。");
        Chart("显示或收起结果图表", "可视化 绘图 柱状图 趋势图 聚类图 chart",
            "选支持绘图的结果表，点「显示或收起图表」。筛选后图表随已加载的匹配行更新。");
        Columns("选择结果显示列", "字段 隐藏 列宽 选择列 恢复默认 表头",
            "点「选择显示列」，勾选要查看的字段后点「应用」。关闭全部选项即可恢复默认显示列。");
        ResultRow("查看完整结果行", "详细信息 所有字段 查看记录 双击",
            "双击表格中的一行，或选中后点「查看完整记录」，查看未在当前窗口显示的其他字段。");
        CopyRow("复制结果行和列名", "表格 粘贴 Excel 剪贴板 Ctrl+C",
            "单击结果行后按 Ctrl+C，把当前显示列的列名和值复制到剪贴板，可粘贴到电子表格。");
        CopyJson("复制完整结果为 JSON", "原始字段 原始记录 复制整行 Ctrl+Shift+C",
            "选中结果行后按 Ctrl+Shift+C，把包括未显示字段的完整记录以 JSON 形式复制到剪贴板。");
        FlipCenter("切换网络图的中心", "切换中心词 共现网络 语义近邻 重复文档 图表",
            "在共现或语义近邻图上点「切换中心词」或「切换中心」，从所选关系的另一端查看相邻项。");
        LoadTable("加载完整结果表", "加载全部 预览 行数 更多数据 全表",
            "预览只含部分数据时点「加载全部」，等待完整表载入后再筛选、排序或查看图表。");
        AllTerms("切换全部词项与高频词", "词频限制 截断 排行 top N 低频词",
            "在词频表点「显示全部」查看低频词，再点「只看前」开头的链接可恢复高频词范围。");
        Evidence("查选中词项的语境", "证据 原文 上下文 共现词对 关键词 溯源 Ctrl+E KWIC",
            "在词频、关键词或共现表选中一行，按 Ctrl+E 打开语境。上下键换文档，左右键换命中。");
        EvidenceText("查看语境对应的全文", "命中 原始文档 阅读正文 Enter",
            "在语境中选中命中文档后点「查看全文」或按 Enter，核对原始标题、文档编号和正文。");
        PreviousHit("查看上一处命中的语境", "上一句 上下文 前一处 证据 左方向键",
            "在语境中按左方向键查看上一处命中。当前文档已到首处时，会转到上一篇的最后一处。");
        NextHit("查看下一处命中的语境", "下一句 上下文 后一处 证据 右方向键",
            "在语境中按右方向键查看下一处命中。当前文档已到末处时，会转到下一篇的第一处。");
        PreviousEvidenceDoc("切换到上一篇命中文档", "上篇 证据 语境 上方向键",
            "在语境中按上方向键，查看上一篇文档的第一处命中，核对标题、文档编号和上下文。");
        NextEvidenceDoc("切换到下一篇命中文档", "下篇 证据 语境 下方向键",
            "在语境中按下方向键，查看下一篇文档的第一处命中，比较相同词项在不同文章中的用法。");
        CopyEvidence("复制当前语境及出处", "证据 摘录 引用 剪贴板 文档编号 Ctrl+C",
            "定位到要保留的命中，点「复制语境」，把文档标题、编号、词序和上下文复制到剪贴板。");
        CloseEvidence("退出语境并回到表格", "关闭 原文 返回结果 返回对照 Esc",
            "在语境中按 Esc，回到之前的结果表或对照表，继续查看、筛选或选择其他词项。");
        ExportEvidence("导出语境和出处", "证据 导出原文 上下文 CSV 引文",
            "先用 Ctrl+E 查看语境，核对目标词或词对，点「导出语境」生成含文档编号和上下文的文件。");
        CompareCounts("对照同次运行的两张表", "分支 词频变化 窗口 差异 对照 Ctrl+D",
            "在有两个同类输出的词频、共现或词项关系表按 Ctrl+D，对照两条分析路径的计数变化。");
        FilterChanges("筛选分支对照里的变化", "仅左表 仅右表 有变化 增加 减少 相同",
            "在对照表的「查看」里选择有变化、增加、减少或仅一侧出现的记录，显示匹配的差异。");
        SwapCounts("交换对照表左右顺序", "左右互换 比较方向 对调",
            "在对照中点「交换左右两张表」，检查两侧的节点名称，按交换后的方向解读各行变化。");
        LeftEvidence("查看左表语境", "对照 左侧证据 左表原文",
            "在对照表选中左侧有计数的行，点「左表语境」，核对该分支实际使用的分词和上下文。");
        RightEvidence("查看右表语境", "对照 右侧证据 右表原文",
            "在对照表选中右侧有计数的行，点「右表语境」，核对该分支实际使用的分词和上下文。");
        ExitCounts("退出分支对照", "关闭比较 返回结果 还原列表 Esc",
            "在分支对照中点「返回结果」或按 Esc，回到进入对照前的结果表，恢复之前的查询。");
        ExportCounts("导出分支对照结果", "对照表 差异 筛选 保存 CSV",
            "在「对照」中选变化范围，按需筛选、排序后点「导出对照」，保留当前匹配的记录。");
        SubmitReview("把选中结果提交复核", "修改建议 合并词项 机构 聚类 提交 审核 待确认 人工核定 改判 怎样复核待确认的立场 情感 分类 分差",
            "选中行点「提交复核」。分类表按 Ctrl+E 看原文，点「送审待确认」批量入队，双击任务核定。");
        QuickDetails("查看快速统计参数", "临时统计 输入指纹 词项 数量 耗时",
            "点临时统计条里的「统计详情」，核对文档数、计算参数、启用规则数与本次输入指纹。");
        QuickAdjust("继续调整快速统计", "继续调整 我想改参数 换个算法 接着调 不想重填",
            "点「继续调整」，保留原来的语料范围和参数。修改后点「开始统计」重新计算，取消可回到当前结果。");
        QuickTrace("查看试切过程", "查看切词效果 试切过程 三篇试切 分词预览 为什么被过滤",
            "先在快速统计中试切三篇。点「试切过程」，对照原文、分词、词表命中和过滤示例。");
        QuickSingles("用词长 1 重试", "保留单字 单字全没了 单字短评 词长一 最小词长重试",
            "当最小词长过滤掉短词且有文档未保留词项时，点「用词长 1 重试」。其他筛选条件仍然生效。");
        QuickAll("试切后统计全部", "统计全部 全部文档 完整统计 结束试切 还有很多篇",
            "试切只展示前三篇。点「统计全部」，用当前参数重算原筛选范围里的每一篇，包含刚才试切的文档。");
        QuickDraft("转为流程草稿", "快速统计保存为工作流 快速统计转为工作流 保存临时分析",
            "先在语料库完成快速统计，再点「转为流程草稿」，核对文档范围、参数与未迁移项，确认后按 Ctrl+K 检查。");
        ExportQuick("导出快速统计", "临时结果 保存统计 快速导出 单独导出",
            "在临时结果点「导出统计」，选择仅当前表、汇总或完整复核，再选文件格式。完整复核可能包含逐篇内容，导出前核对表清单。");
        EndQuick("结束快速统计并恢复筛选", "返回语料库 退出临时 还原查询",
            "需要留存时先导出，再点「返回语料库」，结束本次临时预览并恢复统计前的查询和排序。");
        Export("导出工作流结果", "保存报告 下载结果 Excel XLSX CSV PNG HTML 图片 图表",
            "点「导出结果」先选范围。「仅当前表」保留整张表。筛选后选「按当前显示顺序」，或在图中选点后选「只取图中选集」，再用 CSV 或 Excel 导出。");
        RecentExport("查看最近导出的文件", "导出到哪里 位置 文件夹 找到报告 exports",
            "在正式分析结果页点「最近导出」，核对上次导出的文件名及所在文件夹。");
        PickBar("从图表定位结果行", "柱形 排行 条形图 图元 得分 散点 年度 聚类 网络邻居 选择图表",
            "在结果表展开图表，点击条形、年度数据点、网络邻居或散点，表格会选中并滚动到对应记录。");
        CompareSources("选择对照的左右来源表", "切换分支 左表 右表 对照来源",
            "在分支对照中分别选择「左表」和「右表」，使用两张不同的同类输出，核对计数差异。");
        SearchResults("搜索结果表中的记录", "筛选 查找 Ctrl+F 词频 匹配 对照表",
            "在结果表按 Ctrl+F，输入关键词筛选当前表格中已加载的记录，清空搜索词可恢复列表。");
        SortResults("按列排序结果表", "列标题 排序 升序 降序 词频 匹配 对照表",
            "在结果表中点表头按该列排序，再点同一列反转顺序。箭头标出当前排序方向。");
    }
    History {
        RunInfo("查看运行参数快照", "历史 运行详情 版本 复现 参数文件 配置",
            "在运行记录中选择一次运行，点「运行信息与参数快照」，核对该次配置、时间和运行编号。");
        ChooseRun("切换要查看的运行记录", "选择历史 旧结果 实验组 时间 归档",
            "在运行记录右侧的「运行」列表选择编号和时间，切换到对应记录，再检查节点、日志和产物。");
        RunNodeInfo("核对历史节点的端口与样例", "历史 中间步骤 运行节点 输入 输出 详细信息",
            "在运行记录的「节点」页双击一行，查看输入、输出和样例。有产物时可继续预览。");
        RunNodes("检查各节点耗时和输出", "节点 性能 缓存 命中 时长 结果",
            "在运行记录中选好运行，点「节点」，查看状态、耗时和输出摘要。双击节点可查看详情。");
        Logs("查看运行日志", "错误 失败 警告 出错 排查 日志 log",
            "在运行记录中选好运行，点「日志」，按时间和阶段查找错误，双击一条记录查看完整信息。");
        Plan("查看执行计划", "性能 引擎 并行 复用 缓存 模型 算法 plan",
            "在运行记录中选好运行，点「计划」，核对实际执行的处理路径、引擎、耗时和缓存情况。");
        Artifacts("查看运行产物列表", "历史 中间结果 快照 数据表 节点产物 artifact",
            "在运行记录中选好运行，点「产物」，按输出节点、类型和行数找到要检查的归档结果。");
        PreviewArtifact("预览选中的历史产物", "检查样例 中间表 历史数据",
            "在「产物」中双击一条记录，预览归档内容。表格未完整加载时，可继续点「加载全部」。");
        FullArtifact("加载完整历史产物", "历史表 预览 全部行 完整数据",
            "打开产物预览后点「加载全部」，等待完整数据载入，再用搜索框检索历史记录。");
        ArtifactRow("查看历史产物的完整记录", "历史数据 明细 产物详情 全部字段",
            "在已打开的历史产物中双击一条记录，查看这行的完整字段，核对当时保存的中间数据。");
        CompareRuns("对比两次运行", "历史比较 对比运行 差异 对照 复算 compare",
            "点「对比」，分别选择基准和对照运行，再点「对比」查看变化量。差值按对照减基准计算。");
        ExportHistory("导出所选历史运行", "重新生成 补齐格式 归档数据 规则命中 元数据修改 审计",
            "选好运行后点「导出所选运行」，勾选格式和需要的审计表，从保存的数据生成新文件。");
        LogRow("打开所选日志的详细信息", "查看日志详情 错误信息 完整日志",
            "在运行记录选「日志」，选中一条信息，点「打开所选项」或双击，查看完整字段。");
        SearchHistory("搜索运行记录和日志", "筛选 查找 Ctrl+F 日志 节点 产物",
            "在运行记录按 Ctrl+F，输入关键词筛选当前表格中已加载的记录，清空搜索词可恢复列表。");
        SortHistory("按列排序运行记录", "列标题 排序 升序 降序 日志 节点 产物",
            "在运行记录中点表头按该列排序，再点同一列反转顺序。箭头标出当前排序方向。");
    }
    Reviews {
        NewReview("新建复核建议", "词条修订 机构归并 文档修订 聚类命名 关键词合并 人工复核",
            "点「新建复核」，选修订类型并写依据，点「填写建议」，核对内容后加入队列，暂不写回项目。");
        FilterReviews("切换待复核与全部建议", "未处理 已完成 审核 列表 筛选",
            "点「只看待复核」筛出未处理建议。再点「显示全部」可查看此前已处理的决定。");
        ReviewInfo("查看复核完整记录", "复核 依据 详情 决定 写回历史",
            "选中一条复核建议，点「完整记录」，查看原始提议、目标字段以及已有的处理决定。");
        AcceptReview("确认是否应用复核建议", "采纳 通过 复核 写回项目 变更",
            "选中待复核建议，点「应用修改」，核对影响后再确认。语料或词表有变时需重新运行。");
        RejectReview("确认是否驳回复核建议", "不采纳 拒绝 关闭任务 保持原样",
            "选中待复核建议，点「不采纳」，再次确认后记录决定，项目中的语料和词表保持原样。");
        SearchReviews("搜索复核队列中的记录", "筛选 查找 Ctrl+F 建议 类型 状态",
            "在复核队列按 Ctrl+F，输入关键词筛选当前表格中已加载的记录，清空搜索词可恢复列表。");
        SortReviews("按列排序复核队列", "列标题 排序 升序 降序 建议 类型 状态",
            "在复核队列中点表头按该列排序，再点同一列反转顺序。箭头标出当前排序方向。");
    }
    Experiments {
        NewExperiment("新建对照实验", "变量 参数 取值 基准 实验矩阵 A/B",
            "保存工作流后点「新建实验」，选择变量，点「设置取值」填写对照方案，再保存实验。");
        EditExperiment("编辑选中实验", "修改 方案 参数 实验名称 取值",
            "在实验列表选中方案，点「编辑实验」，调整名称或各组取值并保存，只影响下次实验。");
        RunExperiment("运行选中实验", "批量 方案 计算 参数矩阵 执行",
            "选中实验，点「运行实验」，核对方案数后确认。每组分别记录，最后一组成为当前结果。");
        ExperimentHistory("查看选中实验的最近一次运行", "实验结果 运行记录 历史方案 对照组",
            "选中已运行的实验后点「运行记录」，定位该实验最近的一次运行，核对方案名和参数。");
        SearchExperiments("搜索对照实验中的记录", "筛选 查找 Ctrl+F 实验名称 方案",
            "在对照实验按 Ctrl+F，输入关键词筛选当前表格中已加载的记录，清空搜索词可恢复列表。");
        SortExperiments("按列排序对照实验", "列标题 排序 升序 降序 实验名称 方案",
            "在对照实验中点表头按该列排序，再点同一列反转顺序。箭头标出当前排序方向。");
    }
    Models {
        RefreshModels("刷新本地模型清单", "离线 内置 用户库 已安装 状态 探测 F5",
            "在模型中心按 F5，查看内置和用户库模型的状态、占用与剩余空间。刷新只检查本机清单。");
        ModelInfo("查看默认中文向量模型来源", "BGE Small FP32 许可 版本 文件来源 默认模型",
            "在 BGE Small 中文的「详情与文件来源」中查看版本、许可和文件来源，也可复制清单。");
        VerifyModel("校验默认中文向量模型", "BGE Small FP32 内置 检测 损坏 完整性 SHA-256",
            "在 BGE Small 中文条目点「校验」，等待 SHA-256 检查完成，核对当前使用的模型副本。");
        ChooseModelInfo("查看其他模型详情与文件来源", "模型版本 E5 BGE M3 INT8 中文情感 实体 MiniLM 重排 许可",
            "在模型中心找到目标模型，点「详情与文件来源」，核对用途、输出标签和版本，按需复制来源清单。");
        VerifyOtherModel("选择需要校验的本机模型", "SHA256 校验完整性 内置 加速库 重新校验",
            "在模型中心选择已有的模型或加速包，点「校验」，核对文件是否与内置清单的固定摘要一致。");
        OfflineModel("从本地目录离线恢复模型", "断网 无法下载 离线导入 缺少权重 用户库修复 config.json",
            "缺少模型时点对应条目的「离线导入」，选同版本完整目录内的 config.json，核对文件后再确认导入。");
        RemoveUserModel("确认是否移除用户库模型副本", "清理空间 卸载 删除用户模型 恢复内置版本",
            "在用户库副本旁点「移除用户库副本」，核对名称和影响后再决定。内置模型无法从这里删除。");
        ModelFolder("更改用户模型库位置", "模型存储空间 路径 更换目录 其他盘 磁盘",
            "点「更改位置」，选择本机文件夹并核对路径，点「确认切换」。原文件不会移动或删除。");
        ResetModelFolder("恢复默认用户模型库", "切回 模型目录 还原 默认路径",
            "在用户库路径旁点「恢复默认」，核对当前和目标目录后确认，重新使用工作区下的模型库。");
        Accelerator("安装可选推理加速包", "ONNX Runtime GPU DirectML 显卡 ORT 下载 修复",
            "在模型中心找到 ONNX Runtime + DirectML，点「下载」或「修复」，核对来源和空间后再确认安装。");
        OfflineAccelerator("离线导入推理加速包", "NuGet nupkg DirectML 无网络 手动安装 ORT",
            "把所需的两个 NuGet 包放在同一目录，点加速包的「离线导入」，任选一个文件，核对后确认导入。");
        FilterModels("按类别筛选模型", "筛选模型 本机已有 文本向量 分析模型 加速包 全部",
            "在模型中心点「文本向量」「分析模型」或「本机已有」查看对应条目，点「全部」恢复。");
        RepairModel("联网补齐或修复用户库模型", "下载模型 修复模型 缺少文件 损坏 下载并安装",
            "在模型中心选择缺失或异常的模型，点「下载」或「修复」，核对来源、许可和大小后再决定是否联网安装。");
    }
    Settings {
        Theme("更改界面主题", "外观 颜色 深色 暗色 黑夜 浅色 白色 跟随系统 theme",
            "在设置的「外观与交互」中找到「主题」，选择浅色、深色或跟随系统，观察界面配色。");
        Material("调整窗口材质", "外观 透明 背景 流动玻璃 纯色 云母 mica liquid glass",
            "在「窗口材质」选择流动玻璃、纯色或云母。在外观设置下方核对系统实际启用的效果。");
        Motion("调整界面动效", "外观 动画 减弱 完整 跟随系统 减少运动",
            "在「外观与交互」的「界面动效」中选择跟随系统、减弱或完整，调整界面切换时的动画。");
        Sidebar("收起或展开侧栏", "导航栏 小窗口 紧凑模式 Ctrl+B",
            "按 Ctrl+B 调整侧栏，收起时保留图标，为正文留出空间。窗口较窄时侧栏会自动收起。");
        Threads("设置本机计算线程数", "性能 核心 并行 CPU 线程限制 自动 TEXTFLOW_THREADS",
            "在设置的「本机计算」里选择自动或指定线程上限。重启软件后生效，小任务仍可能串行执行。");
        InferenceBackend("切换默认推理引擎", "运算引擎 计算引擎 切换引擎 推理后端 计算后端 运算后端 默认引擎 GPU Vulkan 显卡 CPU RTen DirectML ONNX Runtime 专用 CPU specialized_gpu",
            "在「设置 → 本机计算 → 推理引擎」手动选择。只影响新建的模型推理任务，清洗和词频统计不调用模型。");
        RunMode("切换完整复算或增量运行", "运行方式 缓存 复用 更新 性能 增量模式",
            "在设置的「本机计算」选择增量运行，查看哪些结果可沿用。想从头计算可选完整复算。切换不会立即运行。");
        Shortcuts("查看键盘快捷键", "热键 键盘 操作 按键 一览 快捷方式 shortcuts",
            "滚到设置页底部的「键盘快捷键」，查看切换页面、查找、编辑、运行、复制和导入的按键组合。");
        Finder("全局查找项目、节点和表格", "搜索 快速定位 跳转 词表 Ctrl+P",
            "按 Ctrl+P，输入项目、节点、词表或结果名称，选择一项并按 Enter，即可定位到对应对象。");
        Monitor("打开资源监控与内存设置", "性能 预估 占用 卡顿 CPU 内存预留 RAM 线程 Ctrl+Shift+M",
            "按 Ctrl+Shift+M 查看实时资源和工作流预估，按需调整系统预留内存并核对可用空间。");
        InstallPlugin("检查并安装本地插件", "扩展 WASM WebAssembly 表格插件 SDK",
            "在设置点「安装插件」，选择 .wasm 文件，核对来源和摘要，确认可信后再安装并启用。");
        ExamplePlugin("查看随包插件示例", "演示 WASM 词项占比 term-share.wasm 插件",
            "在设置点「查看随包示例」，检查示例插件的输入、输出和校验值，需要时再确认安装。");
        PluginInfo("查看已安装插件的版本和校验值", "Wasm 插件详情 SHA256 复制校验值 默认参数",
            "在设置的「表格插件」中点已安装插件的「详情」，核对版本、默认参数和文件校验值。");
        WorkspaceFolder("打开本地工作区目录", "工作区 存储位置 文件夹 路径 workspace",
            "在设置的「本地工作区」点「打开目录」，在文件管理器中查看项目和本机配置所在位置。");
        RefreshWorkspace("刷新项目列表", "重新加载 重读 本地工作区 项目索引 refresh",
            "先保存流程草稿，在设置的「本地工作区」点「刷新项目」，重新读取项目索引和当前数据。");
        Guide("打开离线使用指南", "手册 使用帮助 文档 说明 教程 F1 help",
            "按 F1 打开使用指南，输入功能名查找章节，选择匹配项阅读步骤和示例，按 Esc 返回。");
        HowFirst("咨询 · 第一次分析从哪开始", "新手 上手 怎么用 第一步 从零 入门",
            "按 F1 搜「第一次做分析」，了解从准备语料到核对结果的先后顺序。按 Esc 回到当前工作。");
        HowOwnData("咨询 · 怎样换成自己的资料", "实际数据 真实语料 自己的文件 替换模拟数据",
            "按 F1 搜「用自己的资料做分析」，了解怎样单独新建项目导入真数据，避免与教学资料混用。");
        HowImport("咨询 · 文件乱码或表头不对怎么办", "Excel 表头错位 多张表 说明行 乱码 CSV 编码",
            "按 F1 搜「遇到乱码、说明行或多张表」，核对文件编码、表头位置和工作表，再调整读取设置。");
        HowOffline("咨询 · 断网或内置模型异常怎么办", "下载不到 国内 离线模型 恢复 网络故障 空间不足",
            "按 F1 搜「离线导入和磁盘空间」，区分内置异常和用户库缺失，再按对应方法恢复文件。");
        HowDictionary("咨询 · 为什么词表没有生效", "词表没有命中 分词 错误 停用词 不生效",
            "按 F1 搜「词表为什么没有命中」，检查启用状态、处理次序和匹配条件，再回到工作流核对。");
        HowSampling("咨询 · 怎样限定样本", "筛选 年份 语料范围 随机抽样 复现",
            "按 F1 搜「语料范围与抽样」，了解如何固定研究范围和抽样条件，便于下次复算同一批文档。");
        HowKeywords("咨询 · 如何选择关键词算法", "关键词提取 区别 怎么选 YAKE TextRank TF-IDF",
            "按 F1 搜「选算法」，按语料特点比较关键词提取方法。再回到工作流编辑关键词节点。");
        HowCompare("咨询 · 怎样比较两篇文档", "相似度 词项 文档区别 比较文本",
            "按 F1 搜「用词项比较两篇文档」，了解相似度如何计算，检查统计之前需要哪些处理步骤。");
        HowCluster("咨询 · 聚类和主题有何区别", "文档聚类 词项聚类 主题模型 区别 怎么选",
            "按 F1 搜「分文档、分词，还是找主题」，先确定要分组的对象，再选择相应的分析节点。");
        HowReading("咨询 · 分析结果怎么看", "读表 解读 统计 含义 词频 文档频次",
            "按 F1 搜「读懂分析结果」，熟悉表格和图表的阅读方式，再回到结果页选择相应的表。");
        HowCompute("咨询 · 怎样在命令行复算", "CLI 计算引擎 TextFlow Compute 复现 命令",
            "按 F1 搜「从 Studio 复算」，查阅命令行示例，按本机路径调整参数后再自行执行。");
        HowModels("咨询 · 怎样选择本地模型", "任务 模型区别 推荐 哪个适合 向量 分类 重排",
            "按 F1 搜「按任务选择模型」，根据任务和语言查找合适的模型，回到模型中心检查本机状态。");
        HowMemory("咨询 · 留多少内存合适", "预留 内存不足 卡顿 资源监控 运行前估算",
            "按 F1 搜「给系统留多少内存」，查看预留建议，再按 Ctrl+Shift+M 结合可用内存调整。");
        PluginToggle("启用或停用已安装的表格插件", "插件开关 启用插件 停用插件 禁用插件 Wasm",
            "在设置的表格插件中核对名称、版本和文件指纹，确认后切换「启用」，再到工作流查看。");
        ReserveMemory("设置给系统预留的内存", "内存预留 写入预留 自定义 GiB 可用内存",
            "打开性能监控，在「给系统预留」输入要保留的 GiB 数值，点「应用」后核对新的预算。");
        ResetReserve("恢复自动预留内存", "恢复自动 沿用环境 取消自定预留 内存预算",
            "在性能监控的「给系统预留」点「恢复自动」或「沿用环境」，清除自定值后核对预算。");
    }
}

impl Task {
    pub(crate) fn guide_topic(self) -> Option<&'static str> {
        Some(match self {
            Self::HowFirst => "第一次做分析",
            Self::HowOwnData => "用自己的资料做分析",
            Self::HowImport => "遇到乱码、说明行或多张表",
            Self::HowOffline => "离线导入和磁盘空间",
            Self::HowDictionary => "词表为什么没有命中",
            Self::HowSampling => "语料范围与抽样",
            Self::HowKeywords => "选算法",
            Self::HowCompare => "用词项比较两篇文档",
            Self::HowCluster => "分文档、分词，还是找主题",
            Self::HowReading => "读懂分析结果",
            Self::HowCompute => "从 Studio 复算",
            Self::HowModels => "按任务选择模型",
            Self::HowMemory => "给系统留多少内存",
            _ => return None,
        })
    }

    fn lesson(self) -> Option<usize> {
        match self {
            Self::PaperLesson => Some(1),
            Self::PatentLesson => Some(2),
            Self::MixedLesson => Some(3),
            _ => None,
        }
    }

    pub(super) fn dictionary(self) -> Option<&'static str> {
        Some(match self {
            Self::Stopwords => "stopwords",
            Self::Phrases => "phrase_lexicon",
            Self::Lexicon => "custom_lexicon",
            Self::Synonyms => "synonym_map",
            Self::NearSynonyms => "near_synonym_map",
            Self::StandardTerms => "standard_terms",
            Self::Exclusions => "exclusion_terms",
            Self::Regex => "regex_rules",
            _ => return None,
        })
    }

    fn missing_field(self) -> Option<&'static str> {
        match self {
            Self::MissingYear => Some("year"),
            Self::MissingInstitution => Some("institution"),
            Self::MissingTitle => Some("title"),
            Self::MissingBody => Some("raw_text"),
            Self::MissingSource => Some("source"),
            _ => None,
        }
    }

    fn needs_project(self) -> bool {
        match self.page() {
            Page::Models | Page::Settings => false,
            Page::Projects => matches!(
                self,
                Self::SaveTemplate
                    | Self::Duplicate
                    | Self::Backup
                    | Self::ProjectFolder
                    | Self::DeleteProject
            ),
            _ => true,
        }
    }

    fn requires_saved(self) -> bool {
        self.opens_project()
            || matches!(
                self,
                Self::SaveTemplate
                    | Self::Backup
                    | Self::NewExperiment
                    | Self::EditExperiment
                    | Self::RunExperiment
            )
    }

    fn opens_project(self) -> bool {
        matches!(
            self,
            Self::Practice
                | Self::NewProject
                | Self::OpenProject
                | Self::FromTemplate
                | Self::Duplicate
                | Self::DeleteProject
                | Self::Restore
                | Self::Migrate
                | Self::RefreshWorkspace
        ) || self.lesson().is_some()
    }

    // Never navigate away automatically from ephemeral statistics. These
    // overlays and file reveals preserve the active table and its selection.
    fn keeps_quick(self) -> bool {
        self.page() == Page::Results
            || self.guide_topic().is_some()
            || matches!(
                self,
                Self::Monitor
                    | Self::ReserveMemory
                    | Self::ResetReserve
                    | Self::Guide
                    | Self::Sidebar
                    | Self::ProjectFolder
                    | Self::WorkspaceFolder
            )
    }

    fn evidence_action(self) -> bool {
        use Task::*;
        matches!(
            self,
            EvidenceText
                | ExportEvidence
                | PreviousHit
                | NextHit
                | PreviousEvidenceDoc
                | NextEvidenceDoc
                | CopyEvidence
                | CloseEvidence
        )
    }

    fn comparison_action(self) -> bool {
        use Task::*;
        matches!(
            self,
            FilterChanges
                | SwapCounts
                | CompareSources
                | LeftEvidence
                | RightEvidence
                | ExitCounts
                | ExportCounts
        )
    }

    fn grid_search(self) -> bool {
        use Task::*;
        matches!(
            self,
            SearchCorpus
                | SearchDictionary
                | SearchResults
                | SearchHistory
                | SearchReviews
                | SearchExperiments
        )
    }

    fn grid_sort(self) -> bool {
        use Task::*;
        matches!(
            self,
            SortCorpus | SortDictionary | SortResults | SortHistory | SortReviews | SortExperiments
        )
    }

    pub(crate) fn eligible_model(self, s: &Studio, id: &str) -> bool {
        match self {
            Self::ChooseModelInfo => true,
            Self::VerifyOtherModel => s.model_state(id) != State::Missing,
            Self::OfflineModel | Self::RepairModel => {
                id != ACCELERATOR && !s.bundled_model(id) && s.model_state(id) != State::Ready
            }
            Self::RemoveUserModel => s.model_state(id) != State::Missing && !s.bundled_model(id),
            _ => false,
        }
    }

    fn lesson_id(self, ws: &crate::Workspace) -> Option<&str> {
        let n = self.lesson()?;
        ws.recent_projects
            .iter()
            .find(|project| {
                overview::tutorial::summary(project).is_some_and(|lesson| lesson.number == n)
            })
            .map(|p| p.id.as_str())
    }

    pub(crate) fn blocked(self, s: &Studio) -> Option<&'static str> {
        use Task::*;
        if self.needs_project() && s.project().is_none() {
            return Some("先在「全部项目」打开一个项目，或按 Ctrl+N 新建。");
        }
        if s.analysis.quick.is_some() && !self.keeps_quick() {
            return Some("离开会结束临时统计。请先按需导出，再点「返回语料库」。");
        }
        if s.graph.dirty && self.requires_saved() {
            return Some("先按 Ctrl+S 保存当前工作流，或在工作流中撤销未保存修改。");
        }
        if s.import.active && self.opens_project() {
            return Some("请先回到语料库确认导入，或点「返回语料库」取消当前预览。");
        }
        if self.lesson().is_some() {
            return self.lesson_id(&s.ws).is_none().then_some(
                "未找到这项参考流程。可在精灵球点「选择练习」，选「从头搭一个工作流」。",
            );
        }
        let run_count = s.project().map_or(0, |p| p.run_history.len());
        let no_docs = s.ws.corpus.is_empty();
        let has_row = || {
            s.page == self.page()
                && s.grid.job.is_none()
                && s.grid.items.selected.is_some_and(|i| i < s.record_count())
        };
        let visible = || s.grid.job.is_none() && !s.grid.items.visible.is_empty();
        let draft = &s.graph.draft;
        let selected = &s.graph.selected;
        if self.grid_search() || self.grid_sort() {
            if s.page != self.page() {
                return Some("请先进入对应页面，打开要搜索或排序的表格。");
            }
            if s.page == Page::History && s.history.tab == 5 {
                return Some("请先切到运行、节点、日志或产物表格。");
            }
            if s.record_count() == 0 && s.query.is_empty() {
                return Some("请先选择有记录的表格，再进行搜索或排序。");
            }
            if self.grid_sort() && !visible() {
                return Some("请先等待筛选完成，若没有匹配行请调整搜索词。");
            }
        }
        if self.page() == Page::Corpus {
            let preview = matches!(
                self,
                Mapping
                    | ReaderOptions
                    | LoadMapping
                    | SaveMapping
                    | SaveSpec
                    | SourceProfile
                    | PreviewFile
                    | Reinspect
                    | RepairImport
                    | ConfirmImport
                    | CancelImport
            );
            if preview {
                if !s.import.active {
                    return Some("先按 Ctrl+I 选择语料文件，等导入预览出现。");
                }
                if self == CancelImport {
                    return None;
                }
                if self == ConfirmImport {
                    return (s.import.confirmation().is_err() || s.import.blocked_file().is_some())
                        .then_some("请检查每份文件的正文、去重和读取设置。确认导入前，每份文件都要有有效行，或明确移出本批。");
                }
                let samples = rows(&s.import.preview["samples"]);
                if self == Reinspect {
                    return (!s.import.stale)
                        .then_some("当前预览有效。需要重新读取时可调整读取设置或字段映射。");
                }
                if self == PreviewFile && samples.len() < 2 {
                    return Some("请在导入时同时选入多份文件，才能逐个切换。");
                }
                if self == SourceProfile && s.ws.profiles.is_empty() {
                    return Some("没有可用的来源预设，请直接调整字段映射。");
                }
                if self == RepairImport {
                    if s.import.stale {
                        return Some("请先重新预览，再定位读取失败的文件。");
                    }
                    return (!samples.iter().any(|sample| sample["error"].is_string()))
                        .then_some("本次预览未报告读取失败。遇到乱码时可直接调整读取设置。");
                }
                let Some(sample) = samples.get(s.import.file) else {
                    return Some("当前没有可预览的文件，请返回语料库重新选择。");
                };
                if self == ReaderOptions && !sample["reader"].is_object() {
                    return Some("请在预览中选择支持「读取设置」的文件。");
                }
                if matches!(self, SaveMapping | SaveSpec)
                    && (s.import.stale || !s.import.template.is_object())
                {
                    return Some("先点「重新预览」，核对字段映射后再保存。");
                }
                return None;
            }
            if s.import.active {
                return Some("请先确认当前导入，或点「返回语料库」结束预览。");
            }
        }
        if let Some(key) = self.missing_field() {
            if s.import.active {
                return Some("请先在语料库确认导入或取消预览。");
            }
            return (!s
                .ws
                .corpus
                .missing()
                .iter()
                .any(|&(k, n)| k == key && n > 0))
            .then_some("没有此字段缺失的文档，可在概览查看其他字段的完整度。");
        }
        if self.page() == Page::Workflow {
            if s.ws.workflow().is_none() {
                return Some("当前项目缺少工作流，请先打开有工作流的项目。");
            }
            if draft.nodes.is_empty()
                && !matches!(
                    self,
                    AddNode
                        | FlowSettings
                        | Save
                        | Check
                        | Undo
                        | Redo
                        | Discard
                        | NodeList
                        | MiniMap
                )
            {
                return Some("画布为空，先添加语料输入节点并连接处理和分析节点。");
            }
            if matches!(
                self,
                EditNode
                    | MoveNode
                    | Branch
                    | Link
                    | Unlink
                    | Trace
                    | NodeOutput
                    | DeleteNode
                    | PreviousNode
                    | NextNode
            ) && draft.node(selected).is_none()
            {
                return Some("请先在工作流列表或画布上选中一个节点。");
            }
        }
        if self.page() == Page::History && run_count == 0 {
            return Some("先按 F5 完成一次工作流运行，快速统计不会写入运行记录。");
        }
        if self.page() == Page::Results {
            if let Some(view) = &s.analysis.evidence {
                if !self.evidence_action() {
                    return Some("请先按 Esc 退出语境，返回原来的表格。");
                }
                let docs = &view.data.documents;
                if self == PreviousEvidenceDoc && view.doc == 0 {
                    return Some("当前已经是第一篇命中文档。");
                }
                if self == NextEvidenceDoc && view.doc + 1 >= docs.len() {
                    return Some("当前已经是最后一篇命中文档。");
                }
                if matches!(self, PreviousHit | NextHit)
                    && docs.len() == 1
                    && docs[0].positions.len() == 1
                {
                    return Some("此项只有一处命中，可直接查看全文或复制语境。");
                }
            } else if self.evidence_action() {
                return Some("先在结果表选中词项或词对，按 Ctrl+E 打开语境。");
            }
            if s.analysis.comparison.is_some() {
                if !matches!(
                    self,
                    Evidence | CopyRow | CopyJson | SearchResults | SortResults
                ) && !self.evidence_action()
                    && !self.comparison_action()
                {
                    return Some("请先按 Esc 退出对照，返回分析结果表。");
                }
            } else if self.comparison_action() {
                return Some("请在有同类分支输出的结果表中先按 Ctrl+D 打开对照。");
            }
            if matches!(
                self,
                QuickDetails
                    | QuickDraft
                    | QuickAdjust
                    | QuickTrace
                    | QuickSingles
                    | QuickAll
                    | ExportQuick
                    | EndQuick
            ) && s.analysis.quick.is_none()
            {
                return Some("请先在语料库点「快速统计」并完成计算。");
            }
            if let Some(meta) = &s.analysis.quick {
                match self {
                    QuickTrace if meta["form_values"]["preview_three"] != true => {
                        return Some("请先点「继续调整」，勾选试切三篇，再开始统计。");
                    }
                    QuickSingles if !results::QuickRepeat::KeepSingles.available(meta) => {
                        return Some(
                            "当前没有因词长需要重试的提示。可点「继续调整」修改分词和过滤条件。",
                        );
                    }
                    QuickAll if !results::QuickRepeat::Full.available(meta) => {
                        return Some("当前没有尚待统计的试切文档。请在「统计详情」核对文档数。");
                    }
                    _ => {}
                }
            }
            if matches!(self, QuickDraft | QuickAdjust)
                && s.analysis
                    .quick
                    .as_ref()
                    .is_none_or(|meta| !meta["doc_ids"].is_array())
            {
                return Some("这次统计没有可复用的文档范围。请在语料库重新统计。");
            }
            if matches!(self, Export | SubmitReview | RecentExport | SourceRun)
                && s.analysis.quick.is_some()
            {
                return Some("当前是临时统计。如需保留，请先点「导出统计」再返回语料库。");
            }
            if !matches!(self, Export | RecentExport | ChooseResult) && s.page != Page::Results {
                return Some("先打开「分析结果」，选择要操作的结果表。");
            }
        }
        match self {
            OpenProject if s.ws.recent_projects.is_empty() => {
                Some("没有可打开的项目，请先按 Ctrl+N 新建。")
            }
            ProjectWarnings if s.ws.index_warnings.is_empty() => Some("当前没有项目读取提示。"),
            ProjectFolder if s.ws.active_summary().is_none() => {
                Some("请在「全部项目」重新打开要查看的项目。")
            }
            LessonResult if overview::tutorial::active(s).is_none() || run_count == 0 => {
                Some("在「全部项目」进入 NASA 参考项目，点「运行流程」生成结果。")
            }
            ReadTutorial | TuneTutorial | CompareTutorial => {
                let project = s.project()?;
                let Some(lesson) = overview::tutorial::active(s) else {
                    return Some("在「全部项目」找到随附的论文、专利或机构项目，点「进入」。");
                };
                match self {
                    ReadTutorial if no_docs => {
                        Some("当前项目没有可读的标题。请到「全部项目」选择有文档的 NASA 参考项目。")
                    }
                    TuneTutorial if lesson.window_disabled(&s.graph.draft) => {
                        Some("请先在工作流里把「共现单位」改为「滑动窗口」，窗口宽度才会生效。")
                    }
                    TuneTutorial if lesson.target(s).is_none() => {
                        Some("请先在工作流中检查示例的原始分析节点和参数。")
                    }
                    CompareTutorial if !lesson.can_compare(project) => {
                        Some("请在同一参考流程中完成两次能生成目标结果的运行。")
                    }
                    _ => None,
                }
            }
            Skipped
                if s.last_import.as_ref().is_none_or(|v| {
                    rows(&v["validation_issues"]).is_empty() && rows(&v["renamed_ids"]).is_empty()
                }) =>
            {
                Some("没有可查看的跳过记录。请在导入完成后核对提示。")
            }
            EditDocument | DocumentInfo | CopyText | PreviewDocument | DeleteDocument
                if !has_row() =>
            {
                Some("请到语料库选中一篇文档，等筛选完成。")
            }
            Sources
                if s.project()
                    .is_none_or(|p| p.source_files.is_empty() && p.corpus_resources.is_empty()) =>
            {
                Some("项目还没有来源文件，先按 Ctrl+I 导入语料。")
            }
            Run | RunExperiment if no_docs && !draft.has_table_source() => {
                Some("请导入语料，或在工作流加入「读取数据表」使用已有表格。")
            }
            AllDocuments | SaveView | ChooseView | WorkflowScope | Quick if no_docs => {
                Some("先按 Ctrl+I 导入语料，或在语料库点「新建文档」。")
            }
            SaveView | WorkflowScope | Quick if s.page != Page::Corpus || !visible() => {
                Some("请先打开语料库，确认筛选完成且列表中有文档。")
            }
            EditView | DeleteView if s.page != Page::Corpus || s.import.scope.view().is_none() => {
                Some("请从语料库的范围列表选择已保存的视图。")
            }
            EditView | DeleteView if s.grid.job.is_some() => {
                Some("请等语料视图完成筛选，再修改视图。")
            }
            NewEntry | BatchEntries | EditEntry | ImportSheet | ExportSheet | SheetInfo
            | EntryInfo | DeleteEntry | ChooseSheet | ToggleSheet | PopulatedSheet | AuditRoute
                if s.page != Page::Dictionary =>
            {
                Some("先到词表中心，选择要操作的词表类型和项目词表。")
            }
            NewEntry | BatchEntries if s.edit_target().is_none() => {
                Some("此类型还没有可编辑的项目词表，请先点「新建词表」。")
            }
            EditEntry | DeleteEntry
                if !has_row()
                    || s.dict.loaded["editable"] != true
                    || s.dict.loaded["id"] != s.dict.table
                    || s.edit_target().is_none_or(|t| t.id != s.dict.table) =>
            {
                Some("请在可编辑的项目词表中选中一个词条，内置表只读。")
            }
            EntryInfo if !has_row() => Some("请在词表中选中一行，再查看词条详情。"),
            ExportSheet | SheetInfo | EntryInfo | ToggleSheet | ChooseSheet | PopulatedSheet
            | AuditRoute
                if s.dict.table.is_empty() || s.dict.loaded["id"] != s.dict.table =>
            {
                Some("先选中一张已有词表并等待词条加载完成。")
            }
            ChooseSheet if sheets(s).len() < 2 => {
                Some("当前分类只有一张词表。请先新建词表或换个分类。")
            }
            ToggleSheet if current_sheet(s).is_none() => Some("请重新选择要启用或停用的词表。"),
            PopulatedSheet
                if !rows(&s.dict.loaded["entries"]).is_empty() || populated_sheet(s).is_none() =>
            {
                Some("请在同一类别有其他非空词表时选中空词表，或直接用「词表」列表切换。")
            }
            AuditRoute
                if matches!(s.dict.kind.as_str(), "custom_lexicon" | "phrase_lexicon")
                    || audit_routes(s).len() < 2 =>
            {
                Some("请先运行多路径工作流，再选择停用词等有命中记录的分类。")
            }
            Save | Discard if !s.graph.dirty => Some("工作流没有未保存的修改。"),
            Undo if s.graph.undo.is_empty() => Some("当前没有可撤销的流程编辑。"),
            Redo if s.graph.redo.is_empty() => {
                Some("当前没有可重做的编辑。先在工作流按 Ctrl+Z 撤销一步。")
            }
            PreviousNode if draft.nodes.first().is_some_and(|n| &n.node_id == selected) => {
                Some("已在节点列表的开头。")
            }
            NextNode if draft.nodes.last().is_some_and(|n| &n.node_id == selected) => {
                Some("已在节点列表的末尾。")
            }
            Branch if !draft.can_branch(selected) => Some("请选中一个支持对照的处理或分析节点。"),
            Unlink
                if !draft
                    .edges
                    .iter()
                    .any(|edge| &edge.from_node == selected || &edge.to_node == selected) =>
            {
                Some("选中的节点还没有连接，请选择已有连线的节点。")
            }
            Trace | Fit | Arrange | ZoomIn | ZoomOut | ResetZoom | PanCanvas | MoveNode
            | PreviousNode | NextNode
                if s.page != Page::Workflow =>
            {
                Some("先进入工作流，等画布显示后再操作。")
            }
            ChooseResult if s.result_choices().is_empty() => {
                Some("请先运行工作流或在语料库完成快速统计，生成结果表。")
            }
            SourceRun if run_count == 0 || s.result_choices().is_empty() => {
                Some("请先运行工作流并打开正式分析结果。")
            }
            ResultRow | SubmitReview | CopyRow | CopyJson if !has_row() => {
                Some("请在结果表中选中一条要查看的记录。")
            }
            FlipCenter
                if !s.showing_chart()
                    || !has_row()
                    || !(textflow_core::result_base(&s.analysis.key) == "cooccurrence_table"
                        || results::charts::pair_key(&s.analysis.key)) =>
            {
                Some("请在共现、语义近邻或重复文档表中选中一行，并展开图表。")
            }
            Columns if s.grid.job.is_some() || s.record_count() == 0 => {
                Some("先选择一张有数据的表，等字段加载完成。")
            }
            Chart if !results::charts::supported(&s.analysis.key) || !visible() => {
                Some("请选有可见数据的图表类型，例如「词频统计」，并等待筛选完成。")
            }
            PickBar
                if !s.showing_chart()
                    || !has_row()
                    || !visible()
                    || s.chart_choices().next().is_none() =>
            {
                Some("请先展开有可选条形、年度、网络邻居或散点的图表，并等待数据载入。")
            }
            AllTerms
                if s.project()
                    .and_then(|p| s.analysis.frequency_limit(p, s.record_count()))
                    .is_none() =>
            {
                Some("先选有高频排行限制的词频表，并加载全部记录。")
            }
            LoadTable if s.analysis.loading.is_some() => Some("正在读取结果，请等当前加载完成。"),
            LoadTable if result_size(s) <= s.record_count() => {
                Some("当前表已全部载入。可切换到仅有部分预览的表。")
            }
            Evidence if !has_row() || s.evidence_target().is_none() => {
                Some("请在有逐篇分词记录的词频、关键词或共现表中选中一行。")
            }
            LeftEvidence | RightEvidence => {
                let key = if self == LeftEvidence {
                    "left_count"
                } else {
                    "right_count"
                };
                (!has_row()
                    || s.evidence_target().is_none()
                    || s.grid
                        .items
                        .selected
                        .is_none_or(|i| s.cell(i, key).is_null()))
                .then_some("请在对照表选中这一侧有计数和对应分词记录的词项或词对。")
            }
            CompareCounts | CompareSources if !s.can_compare_counts() => {
                Some("先用两个同类节点生成可对照的结果，再选中其中一张表。")
            }
            ExportCounts if s.analysis.comparison.is_none() || !visible() => {
                Some("请先打开「对照」，并选择有记录的筛选范围。")
            }
            Export if run_count == 0 => Some("请先运行工作流。有临时结果时可点「导出统计」。"),
            RecentExport if s.export.is_none() => {
                Some("本次打开项目后还没有导出文件，请先导出一次。")
            }
            CompareRuns if run_count < 2 => Some("请先完成两次工作流运行，再对比两份记录。"),
            RunNodeInfo if s.history.tab != 1 || !has_row() => {
                Some("请在运行记录的「节点」中选中要查看的一行。")
            }
            LogRow if s.history.tab != 2 || !has_row() => {
                Some("请在运行记录的「日志」中选择一条信息。")
            }
            ArtifactRow if s.history.tab != 4 || !has_row() => {
                Some("请打开历史表格产物，选中要查看的一行。")
            }
            PreviewArtifact if s.history.tab != 3 || !has_row() => {
                Some("请在运行记录的「产物」中选中一条记录。")
            }
            FullArtifact
                if s.page != Page::History
                    || s.history.tab != 4
                    || !s.history.more
                    || s.history.artifact_id.is_empty() =>
            {
                Some("请先打开行数超出预览范围的历史表格产物。")
            }
            FilterReviews if s.project().is_none_or(|p| p.review_tasks.is_empty()) => {
                Some("请先新建复核，或从分析结果提交一条建议。")
            }
            ReviewInfo if !has_row() => Some("请到复核队列选中一条记录。"),
            AcceptReview | RejectReview
                if !has_row() || s.selected().is_none_or(|row| row["status"] != "open") =>
            {
                Some("请到复核队列选中一条尚未处理的建议。")
            }
            NewExperiment if s.ws.workflow().is_none_or(|flow| flow.nodes.is_empty()) => {
                Some("请先添加带有可调参数的节点，连接并保存工作流。")
            }
            EditExperiment | RunExperiment if !has_row() => {
                Some("请到对照实验选中一个已保存的方案。")
            }
            ExperimentHistory if !has_row() || experiment_run(s).is_none() => {
                Some("请在对照实验中选中一个已有运行记录的方案。")
            }
            PluginInfo | PluginToggle
                if !s
                    .ws
                    .wasm_plugins
                    .iter()
                    .any(|p| !p["path"].is_string() && !field(p, "sha256").is_empty()) =>
            {
                Some("当前没有已安装的表格插件。可先查看随包示例。")
            }
            ExamplePlugin
                if s.ws
                    .wasm_plugins
                    .iter()
                    .any(|p| p["manifest"]["id"] == "studio.term-share") =>
            {
                Some("随包示例已安装。可在「表格插件」查看详情或到工作流中添加。")
            }
            VerifyOtherModel | RemoveUserModel | OfflineModel | RepairModel
                if !textflow_models::catalog()
                    .iter()
                    .any(|m| self.eligible_model(s, &m.id)) =>
            {
                Some(if self == OfflineModel {
                    "没有需要离线导入的模型。内置异常请查阅「断网或内置模型异常怎么办」。"
                } else if self == RepairModel {
                    "用户库没有待修复的模型。内置文件异常时请重新解压或安装完整发行包。"
                } else if self == RemoveUserModel {
                    "当前没有可移除的用户库副本。内置文件受保护。"
                } else {
                    "没有可校验的文件，请先刷新本地模型清单。"
                })
            }
            RunMode if s.ws.workflow().is_none() => {
                Some("先打开一个有工作流的项目，再调整本次会话的运行方式。")
            }
            ResetReserve if s.prefs.reserve_mib.is_none() => {
                Some("当前已使用自动预留或环境设置，无需恢复。")
            }
            Threads
                if std::env::var("TEXTFLOW_THREADS")
                    .ok()
                    .and_then(|v| v.parse::<u8>().ok())
                    .is_some_and(|v| (1..=32).contains(&v)) =>
            {
                Some("当前由 TEXTFLOW_THREADS 指定上限，取消该环境变量并重启后可调整。")
            }
            VerifyModel if s.model_state(BGE) == State::Missing => {
                Some("未找到默认中文模型，请先在模型中心刷新并检查文件。")
            }
            ModelFolder | ResetModelFolder if textflow_models::has_override() => {
                Some("当前由 TEXTFLOW_MODEL_DIR 指定位置，取消该环境变量并重启后可切换。")
            }
            ResetModelFolder if s.model_root() == s.workspace_dir.join("models") => {
                Some("当前使用的已经是默认用户模型库。")
            }
            Accelerator | OfflineAccelerator if model(ACCELERATOR).is_err() => {
                Some("该可选加速包只适用于 Windows x64，其他平台可用内置 CPU 推理。")
            }
            Accelerator | OfflineAccelerator if s.model_state(ACCELERATOR) == State::Ready => {
                Some("加速包已就绪，可在工作流的推理参数中选择引擎。")
            }
            _ => None,
        }
    }
}

// The user may select an older run, leave History to inspect results, then
// request its export or snapshot via F2. Only fall back when that run is gone.
fn enter_history(history: &mut crate::research::History, run_count: usize) {
    history.index = history.index.min(run_count.saturating_sub(1));
    history.tab = 0;
}

fn experiment_run(s: &Studio) -> Option<usize> {
    let row = s.selected()?;
    let id = row["experiment_id"].as_str()?.trim();
    if id.is_empty() {
        return None;
    }
    s.project()?
        .run_history
        .iter()
        .rposition(|run| run["experiment_id"] == id)
}

// Use the standard form and validation path. An unmatched selection (notably
// a model to remove) requires a conscious choice before the user can proceed.
fn picker<T: PartialEq + 'static>(
    label: &'static str,
    verb: &'static str,
    detail: &'static str,
    choices: Vec<(T, String)>,
    selected: Option<&T>,
    apply: impl Fn(&mut Studio, &T, &mut Window, &mut Context<Studio>) -> anyhow::Result<()> + 'static,
) -> Form {
    let initial = choices
        .iter()
        .position(|(value, _)| Some(value) == selected)
        .map(|index| index.to_string())
        .unwrap_or_default();
    let mut options: Vec<_> = choices
        .iter()
        .enumerate()
        .map(|(i, (_, name))| (i.to_string(), name.clone()))
        .collect();
    if initial.is_empty() {
        options.insert(0, (String::new(), "请选择".to_owned()));
    }
    Form::new(
        label,
        vec![Item::pick("option", label, initial, options).required()],
    )
    .detail(detail)
    .commit(verb, move |s, v, w, cx| {
        let index = field(&v, "option").parse::<usize>()?;
        let (value, _) = choices
            .get(index)
            .ok_or_else(|| anyhow::anyhow!("请重新选择"))?;
        apply(s, value, w, cx)
    })
}

fn sheets(s: &Studio) -> &[crate::model::Sheet] {
    s.project()
        .and_then(|p| p.dictionary_set.collections.get(&s.dict.kind))
        .map_or(&[], |collection| collection.tables.as_slice())
}

fn current_sheet(s: &Studio) -> Option<&crate::model::Sheet> {
    sheets(s).iter().find(|sheet| sheet.id == s.dict.table)
}

fn populated_sheet(s: &Studio) -> Option<&crate::model::Sheet> {
    sheets(s)
        .iter()
        .filter(|sheet| sheet.id != s.dict.table && sheet.entry_count > 0)
        .max_by_key(|sheet| sheet.entry_count)
}

fn audit_routes(s: &Studio) -> &[crate::Value] {
    s.project()
        .and_then(crate::Project::latest)
        .map_or(&[], |run| rows(&run["execution_plan"]["route_names"]))
}

fn toggle_sheet(s: &Studio, sheet: &crate::model::Sheet) -> Form {
    let (pid, kind, id, enabled) = (
        s.pid().to_owned(),
        s.dict.kind.clone(),
        sheet.id.clone(),
        sheet.enabled,
    );
    Form::new(
        "当前词表的启用状态",
        vec![
            Item::note("项目", s.project().map_or("", |p| p.name.as_str())),
            Item::note("词表", format!("{} · {}", sheet.name, id)),
            Item::flag("enabled", "启用", enabled),
        ],
    )
    .detail("应用后仅改变当前项目中这张词表的启用状态，保留全部词条。")
    .commit("应用到项目", move |s, v, w, cx| {
        anyhow::ensure!(
            s.pid() == pid
                && s.dict.kind == kind
                && s.dict.table == id
                && current_sheet(s).is_some_and(|sheet| sheet.enabled == enabled)
                && s.dict.loaded["id"] == id
                && s.dict.loaded["enabled"] == enabled,
            "词表已变化，请重新选择。"
        );
        let new = v["enabled"]
            .as_bool()
            .ok_or_else(|| anyhow::anyhow!("请选择启用状态"))?;
        if new != enabled {
            s.send(
                Op::EditTable,
                json!({"kind":kind,"table_id":id,"operation":"enable","enabled":new}),
                w,
                cx,
            );
        }
        Ok(())
    })
}

fn sort_picker(s: &Studio) -> Form {
    // Reuse the page's real columns, including narrow layouts, chosen
    // result fields, the loaded artifact and the active comparison metric.
    let cols = match s.page {
        Page::Corpus => Studio::corpus_columns(
            s.grid.detail && s.selected().is_some(),
            s.panel_width > 800.,
        ),
        Page::Dictionary => s.dictionary_columns(),
        Page::Results => s.result_columns(),
        Page::History => s.run_columns(s.panel_width > 822.),
        Page::Reviews => Studio::review_columns(s.panel_width > 806.),
        Page::Experiments => Studio::experiment_columns(),
        _ => unreachable!("only tables can be sorted"),
    };
    let page = s.page;
    let options = cols
        .into_iter()
        .map(|(key, title, _)| (key, title))
        .collect();
    picker(
        "排序列",
        "按列排序",
        "选择一个表头。再次选择同一列会反转排序方向。",
        options,
        s.grid.items.sort.as_ref().map(|(k, _)| k),
        move |s, key, _, cx| {
            anyhow::ensure!(
                s.page == page && s.grid.job.is_none(),
                "请等当前表格更新完成，再重新选择表头。"
            );
            s.grid.items.sort_by(key);
            s.rebuild_grid(cx);
            cx.notify();
            Ok(())
        },
    )
}

fn project_picker(s: &Studio) -> Form {
    let options =
        s.ws.recent_projects
            .iter()
            .map(|pr| {
                (
                    pr.id.clone(),
                    format!("{} · {} 篇 · {}", pr.name, pr.document_count, pr.id),
                )
            })
            .collect();
    picker(
        "打开项目",
        "打开",
        "请核对项目名称、文档数和编号，避免选错同名项目。",
        options,
        None,
        |s, id, w, cx| {
            anyhow::ensure!(
                s.ws.recent_projects.iter().any(|pr| &pr.id == id),
                "项目列表已变化，请刷新后重试。"
            );
            if let Some(reason) = Task::OpenProject.blocked(s) {
                anyhow::bail!(reason);
            }
            if id == s.pid() {
                s.go(Page::Overview, w, cx);
            } else {
                s.send(Op::OpenProject, json!({"project_id":id}), w, cx);
            }
            Ok(())
        },
    )
}

fn preview_decision(s: &Studio, import: bool) -> Form {
    let pid = s.pid().to_owned();
    let paths = s.import.paths.clone();
    let request = if import {
        s.import.confirmation().ok()
    } else {
        None
    };
    let (title, action, detail) = if import {
        (
            "核对导入目标",
            "确认导入",
            "请先核对预览和正文。导入后会追加到此项目，已有文档将和新资料一起参与分析。",
        )
    } else {
        (
            "放弃当前预览？",
            "放弃预览",
            "将放弃本次预览和未保存的字段改动，原始文件和项目中已有的文档仍会保留。",
        )
    };
    Form::new(
        title,
        vec![
            Item::note("目标项目", s.project().map_or("", |p| p.name.as_str())),
            Item::note("现有文档", format!("{} 篇", s.ws.corpus.len())),
            Item::note("所选文件", format!("{} 个", paths.len())),
            Item::note(
                "首个文件",
                paths
                    .first()
                    .map_or_else(String::new, |p| p.display().to_string()),
            ),
        ],
    )
    .detail(detail)
    .commit(action, move |s, _, w, cx| {
        anyhow::ensure!(
            s.pid() == pid && s.import.active && paths == s.import.paths,
            "目标项目或选中的文件已变化，请重新预览。"
        );
        if import {
            anyhow::ensure!(
                Some(s.import.confirmation()?) == request,
                "预览有变化，请重新核对。"
            );
            s.confirm_import(w, cx);
        } else {
            s.import.discard();
            s.go(Page::Corpus, w, cx);
        }
        Ok(())
    })
}

fn move_node_form(s: &Studio) -> Form {
    let id = s.graph.selected.clone();
    let node = s.graph.draft.node(&id).expect("checked by MoveNode");
    let before = node.position;
    Form::new(
        "调整节点坐标",
        vec![
            Item::note("节点", format!("{} · {}", node.label, id)),
            Item::line("x", "横坐标", before.x.to_string()).required(),
            Item::line("y", "纵坐标", before.y.to_string()).required(),
        ],
    )
    .detail("横坐标向右增加，纵坐标向下增加。应用后可按 Ctrl+Z 撤销，保存流程后才写入项目。")
    .commit("移动节点", move |s, v, _, cx| {
        anyhow::ensure!(
            s.graph.selected == id
                && s.graph
                    .draft
                    .node(&id)
                    .is_some_and(|n| n.position == before),
            "当前节点已变化，请重新选择。"
        );
        let mut to = before;
        to.x = field(&v, "x").parse::<f32>()?;
        to.y = field(&v, "y").parse::<f32>()?;
        anyhow::ensure!(
            to.x.is_finite()
                && to.y.is_finite()
                && to.x.abs() <= i32::MAX as f32
                && to.y.abs() <= i32::MAX as f32,
            "请填入有效的画布坐标。"
        );
        if before != to {
            anyhow::ensure!(
                !s.graph
                    .draft
                    .nodes
                    .iter()
                    .any(|n| n.node_id != id && n.position == to),
                "已有节点占用此位置，请换一个坐标。"
            );
            s.graph.start_edit();
            s.graph.draft.node_mut(&id).unwrap().position = to;
        }
        s.graph.center(&id);
        cx.notify();
        Ok(())
    })
}

fn view_picker(s: &Studio) -> Form {
    let mut options = vec![(Scope::All, "全部语料".to_owned())];
    if let Some(project) = s.project() {
        options.extend(project.corpus_views.iter().map(|v| {
            (
                Scope::View(field(v, "id").to_owned()),
                format!("视图 · {}", field(v, "name")),
            )
        }));
    }
    let docs = &s.ws.corpus;
    let (key, ranks) = docs.top_sources();
    let label = crate::corpus::field_label(key);
    options.extend(ranks.iter().map(|(name, n)| {
        (
            Scope::Exact(key, name.clone()),
            format!("{label} · {name} · {n} 篇"),
        )
    }));
    options.extend(docs.missing().iter().filter_map(|&(key, n)| {
        if n == 0 {
            return None;
        }
        let name = if key == "year" {
            "年份缺失或无效".to_owned()
        } else {
            format!("缺少{}", crate::corpus::field_label(key))
        };
        Some((Scope::Missing(key), format!("{name} · {n} 篇")))
    }));
    options.extend(docs.years().iter().rev().filter_map(|(year, n)| {
        Some((
            Scope::Year(year.parse().ok()?),
            format!("{year} 年 · {n} 篇"),
        ))
    }));
    picker(
        "语料范围",
        "查看语料",
        "切换范围会清空搜索词。此操作只筛选列表，不改变工作流输入。",
        options,
        Some(&s.import.scope),
        |s, scope, w, cx| {
            s.jump_to_scope(scope.clone(), w, cx);
            Ok(())
        },
    )
}

fn appearance_picker(s: &Studio, task: Task) -> Form {
    let (key, label, names, initial) = match task {
        Task::Theme => (0, "主题", ["跟随系统", "浅色", "深色"], s.prefs.mode),
        Task::Material => (1, "窗口材质", ["流动玻璃", "纯色", "云母"], s.prefs.surface),
        Task::Motion => (2, "界面动效", ["跟随系统", "减弱", "完整"], s.prefs.motion),
        _ => unreachable!(),
    };
    let choices = names
        .into_iter()
        .enumerate()
        .map(|(i, label)| (i as u8, label.to_owned()))
        .collect();
    picker(
        label,
        "应用",
        "选择后应用到当前窗口，并保存本机偏好。实际效果取决于系统支持。",
        choices,
        Some(&initial),
        move |s, v, w, cx| {
            s.configure(key, *v, w, cx);
            Ok(())
        },
    )
}

fn result_size(s: &Studio) -> usize {
    let key = &s.analysis.key;
    if let Some(meta) = &s.analysis.quick {
        meta["result_counts"][key].as_u64().unwrap_or_default() as usize
    } else {
        s.project()
            .and_then(|p| p.result_counts.get(key))
            .copied()
            .unwrap_or_default()
    }
}

impl Task {
    pub(crate) fn perform(self, s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
        use Task::*;
        // Revalidate when the user acts. The active project, draft, table or
        // selection may have changed since a search result was displayed.
        if let Some(reason) = self.blocked(s) {
            s.notice.attention(reason);
            cx.notify();
            return;
        }
        // go() clears the current grid. Never do that to the source of a
        // selection, filter or comparison. A dictionary switch loads its own
        // table asynchronously and must not race a second command.
        let page = self.page();
        if page != s.page {
            match page {
                Page::History => {
                    let run_count = s.project().map_or(0, |p| p.run_history.len());
                    enter_history(&mut s.history, run_count);
                    s.go(page, w, cx);
                }
                Page::Models => s.open_models(w, cx),
                Page::Dictionary => {}
                _ if matches!(
                    self,
                    Monitor
                        | ReserveMemory
                        | ResetReserve
                        | Guide
                        | Finder
                        | Sidebar
                        | ProjectFolder
                        | WorkspaceFolder
                ) || self.guide_topic().is_some() => {}
                _ if self.lesson().is_some() || self.missing_field().is_some() => {}
                _ => s.go(page, w, cx),
            }
        }
        match self {
            SearchCorpus | SearchDictionary | SearchResults | SearchHistory | SearchReviews
            | SearchExperiments => {
                s.search.update(cx, |input, cx| input.focus(w, cx));
                cx.notify();
            }
            SortCorpus | SortDictionary | SortResults | SortHistory | SortReviews
            | SortExperiments => {
                if self == SortResults {
                    s.reveal_result_grid();
                }
                s.show(sort_picker(s), w, cx);
            }
            Practice => s.coach_home(w, cx),
            OpenProject => s.show(project_picker(s), w, cx),
            NewProject => s.new_project("", w, cx),
            PaperLesson | PatentLesson | MixedLesson => {
                if let Some(id) = self.lesson_id(&s.ws) {
                    if id == s.pid() {
                        s.go(Page::Overview, w, cx);
                    } else {
                        s.send(Op::OpenProject, json!({"project_id":id}), w, cx);
                    }
                }
            }
            FromTemplate => s.send(Op::ListProjectTemplates, json!({}), w, cx),
            SaveTemplate | Duplicate => {
                if let Some(project) = s.project() {
                    let (id, name) = (project.id.clone(), project.name.clone());
                    if self == SaveTemplate {
                        s.save_template(id, name, w, cx);
                    } else {
                        s.duplicate_project(id, &name, w, cx);
                    }
                }
            }
            Backup => s.save_as(
                &format!("{}.tfproj", s.pid()),
                Op::ExportProjectBackup,
                json!({"project_id": s.pid()}),
                w,
                cx,
            ),
            Restore => s.pick_package(w, cx),
            Migrate => s.pick_migration(w, cx),
            ProjectFolder => {
                if let Some(project) = s.ws.active_summary() {
                    cx.open_with_system(&project.path);
                }
            }
            ProjectWarnings => s.details("工作区读取提示", &json!(s.ws.index_warnings), w, cx),
            DeleteProject => {
                if let Some(project) = s.project() {
                    s.ask(
                        Question::new(
                            "删除本地项目？",
                            format!(
                                "永久删除「{}」及其中的语料、流程、运行记录与导出文件。",
                                project.name
                            ),
                            "删除项目",
                        )
                        .destructive(),
                        Confirm::Submit(Op::DeleteProject, json!({"project_id":project.id})),
                        w,
                        cx,
                    );
                }
            }
            ProjectInfo => s.project_info(w, cx),
            EditProject => s.edit_project(w, cx),
            MissingYear | MissingInstitution | MissingBody | MissingTitle | MissingSource => {
                if let Some(key) = self.missing_field() {
                    s.jump_to_scope(Scope::Missing(key), w, cx);
                }
            }
            LessonResult => {
                s.open_tutorial_result(w, cx);
            }
            ReadTutorial | TuneTutorial | CompareTutorial => {
                if let Some(lesson) = overview::tutorial::active(s) {
                    match self {
                        ReadTutorial => s.read_tutorial(lesson, w, cx),
                        TuneTutorial => s.tune_tutorial(lesson, w, cx),
                        CompareTutorial => s.compare_tutorial(lesson, w, cx),
                        _ => unreachable!(),
                    }
                }
            }
            ImportCorpus => s.pick_corpus(w, cx),
            PasteFiles | DropFiles => {
                w.focus(&s.focus, cx);
                if !s.accepts_files() {
                    s.notice.attention("请关闭弹窗并回到语料库后再导入文件。");
                } else if self == DropFiles {
                    s.notice
                        .done("把本地语料文件拖进此区域，松开后先预览，再确认导入。");
                } else if let Some(content @ gpui_liquid_glass::DropContent::Paths(_)) = cx
                    .read_from_clipboard()
                    .and_then(gpui_liquid_glass::DropContent::from_clipboard)
                {
                    s.dropped_files(&content, w, cx);
                } else {
                    s.notice.attention(
                        "请先在文件管理器中复制文件，再按 Ctrl+V。粘贴纯文本请用「新建文档」。",
                    );
                }
                cx.notify();
            }
            // Existing documents already trigger the ordinary append confirmation.
            ConfirmImport if !s.ws.corpus.is_empty() => s.confirm_import(w, cx),
            ConfirmImport | CancelImport => {
                s.show(preview_decision(s, self == ConfirmImport), w, cx)
            }
            SourceProfile => {
                let options =
                    s.ws.profiles
                        .iter()
                        .enumerate()
                        .map(|(index, v)| (index, field(v, "name").to_owned()))
                        .collect();
                let current =
                    s.ws.profiles
                        .iter()
                        .position(|v| v["source_profile"] == s.import.template["source_profile"]);
                s.show(
                    picker(
                        "来源",
                        "更新预览",
                        "选用预设将替换当前字段映射并重新预览，请核对正文和元数据。",
                        options,
                        current.as_ref(),
                        |s, index, w, cx| {
                            let profile =
                                s.ws.profiles
                                    .get(*index)
                                    .ok_or_else(|| anyhow::anyhow!("请重新选择来源"))?;
                            let mode = s.import.mode();
                            s.import.template = profile.clone();
                            if mode != s.import.mode() {
                                mode.apply(&mut s.import.template);
                            }
                            s.inspect(w, cx);
                            Ok(())
                        },
                    ),
                    w,
                    cx,
                );
            }
            PreviewFile => {
                let options = rows(&s.import.preview["samples"])
                    .iter()
                    .enumerate()
                    .map(|(i, src)| {
                        let prefix = if src["error"].is_string() {
                            "需修正 · "
                        } else {
                            ""
                        };
                        (i, format!("{prefix}{}", field(src, "path")))
                    })
                    .collect();
                s.show(
                    picker(
                        "文件",
                        "切换文件",
                        "仅切换要预览的文件，保留已选的全部文件。",
                        options,
                        Some(&s.import.file),
                        |s, index, _, cx| {
                            s.import.select_file(*index);
                            reset(&s.aux);
                            cx.notify();
                            Ok(())
                        },
                    ),
                    w,
                    cx,
                );
            }
            Reinspect => s.inspect(w, cx),
            RepairImport => {
                if let Some(i) = rows(&s.import.preview["samples"])
                    .iter()
                    .position(|sample| sample["error"].is_string())
                {
                    s.import.select_file(i);
                    reset(&s.aux);
                    s.source_options_form(i, w, cx);
                }
            }
            Mapping => s.map_form(w, cx),
            ReaderOptions => s.source_options_form(s.import.file, w, cx),
            LoadMapping => s.send(Op::ListImportTemplates, json!({}), w, cx),
            SaveMapping | SaveSpec => s.save_import_config(self == SaveMapping, w, cx),
            Skipped => s.skipped(w, cx),
            NewDocument => s.edit_document(None, w, cx),
            EditDocument => s.edit_document(s.grid.items.selected, w, cx),
            DeleteDocument => s.remove_document(w, cx),
            CopyText => {
                if let Some(text) = s.selected().map(|row| string(&row["raw_text"])) {
                    s.copy(text, cx);
                }
            }
            PreviewDocument => {
                s.grid.detail = !s.grid.detail;
                cx.notify();
            }
            DocumentInfo => {
                if let Some(record) = s.selected().map(|row| row.into_owned()) {
                    s.document_info(&record, w, cx);
                }
            }
            Sources => s.sources(w, cx),
            AllDocuments => s.jump_to_scope(Scope::All, w, cx),
            ChooseView => s.show(view_picker(s), w, cx),
            SaveView | EditView => s.view_form(self == EditView, w, cx),
            DeleteView => s.ask(
                Question::new(
                    "删除当前视图？",
                    "只会移除本视图的筛选条件，文档全部保留。",
                    "删除视图",
                )
                .destructive(),
                Confirm::Submit(
                    Op::DeleteCorpusView,
                    json!({"view_id":s.import.scope.view()}),
                ),
                w,
                cx,
            ),
            WorkflowScope => s.workflow_scope(w, cx),
            Quick => s.quick_form(w, cx),
            NewSheet => s.new_sheet(w, cx),
            ChooseSheet => {
                let options = sheets(s)
                    .iter()
                    .map(|t| {
                        let state = if t.enabled { "启用" } else { "停用" };
                        (
                            t.id.clone(),
                            format!("{} · {} 条 · {state}", t.name, t.entry_count),
                        )
                    })
                    .collect();
                s.show(
                    picker(
                        "词表",
                        "切换词表",
                        "切换会重置当前搜索和排序。",
                        options,
                        Some(&s.dict.table),
                        |s, id, w, cx| {
                            anyhow::ensure!(
                                sheets(s).iter().any(|t| &t.id == id),
                                "词表已变化，请重新选择。"
                            );
                            if *id != s.dict.table {
                                s.switch_dictionary(s.dict.kind.clone(), id.clone(), w, cx);
                            }
                            Ok(())
                        },
                    ),
                    w,
                    cx,
                );
            }
            ToggleSheet => {
                if let Some(sheet) = current_sheet(s) {
                    s.show(toggle_sheet(s, sheet), w, cx);
                }
            }
            PopulatedSheet => {
                if let Some(sheet) = populated_sheet(s) {
                    s.switch_dictionary(s.dict.kind.clone(), sheet.id.clone(), w, cx);
                }
            }
            AuditRoute => {
                let options = audit_routes(s)
                    .iter()
                    .enumerate()
                    .map(|(i, v)| (i + 1, format!("{} · {}", i + 1, string(v))))
                    .collect();
                s.show(
                    picker(
                        "命中来源",
                        "选择路径",
                        "按上一次运行的路径查看规则命中。",
                        options,
                        Some(&s.dict.audit_route),
                        |s, route, w, cx| {
                            if s.dict.audit_route != *route {
                                s.dict.audit_route = *route;
                                s.dict.loaded = Default::default();
                                s.load_sheet(w, cx);
                            }
                            Ok(())
                        },
                    ),
                    w,
                    cx,
                );
            }
            Stopwords | Phrases | Lexicon | Synonyms | NearSynonyms | StandardTerms
            | Exclusions | Regex => {
                if let Some(kind) = self.dictionary() {
                    let table = if s.dict.kind == kind {
                        s.dict.table.clone()
                    } else {
                        String::new()
                    };
                    s.switch_dictionary(kind.to_owned(), table, w, cx);
                }
            }
            NewEntry => s.edit_entry(None, w, cx),
            BatchEntries => s.batch_terms(w, cx),
            EditEntry => s.edit_entry(s.grid.items.selected, w, cx),
            DeleteEntry => s.remove_entry(w, cx),
            EntryInfo => {
                if let Some(record) = s.selected().map(|row| row.into_owned()) {
                    s.details("词条详情", &record, w, cx);
                }
            }
            SheetInfo => {
                let fields = [
                    ("名称", "name"),
                    ("说明", "description"),
                    ("版本", "version"),
                    ("来源", "source_url"),
                    ("编号", "id"),
                ]
                .into_iter()
                .map(|(label, key)| Item::note(label, string(&s.dict.loaded[key])))
                .collect();
                s.show(Form::new("词表信息", fields), w, cx);
            }
            ImportSheet => s.import_dictionary(w, cx),
            ExportSheet => s.save_as(
                &format!("{}.json", s.dict.kind),
                Op::ExportDictionarySheet,
                json!({"kind":s.dict.kind, "table_id":s.dict.table}),
                w,
                cx,
            ),
            AddNode => s.add_node(w, cx),
            EditNode => s.edit_node(w, cx),
            MoveNode => s.show(move_node_form(s), w, cx),
            ResetZoom => {
                s.graph.reset_zoom();
                w.focus(&s.focus, cx);
                cx.notify();
            }
            PanCanvas => {
                let options = [
                    ("left", "向左"),
                    ("right", "向右"),
                    ("up", "向上"),
                    ("down", "向下"),
                ]
                .into_iter()
                .map(|(id, name)| (id, name.to_owned()))
                .collect();
                s.show(
                    picker(
                        "平移视野",
                        "移动",
                        "移动视野后可继续按方向键平移，按 Home 查看全图。",
                        options,
                        None,
                        |s, key, w, cx| {
                            w.focus(&s.focus, cx);
                            s.graph_key(key, w, cx);
                            Ok(())
                        },
                    ),
                    w,
                    cx,
                );
            }
            DeleteNode => s.remove_node(w, cx),
            Undo | Redo => {
                s.graph.history(self == Redo);
                cx.notify();
            }
            Discard => s.ask(
                Question::new("放弃未保存的修改？", "恢复到上次保存的流程。", "放弃修改")
                    .destructive(),
                Confirm::Discard,
                w,
                cx,
            ),
            MiniMap => {
                s.graph.map_hidden = !s.graph.map_hidden;
                cx.notify();
            }
            NodeList => {
                s.graph.tree_hidden = !s.graph.tree_hidden;
                if !s.graph.tree_hidden {
                    s.graph.reveal_selected();
                }
                cx.notify();
            }
            Branch => s.branch_node(w, cx),
            Link => s.link_node(w, cx),
            Unlink => s.unlink_node(w, cx),
            Trace | Arrange | Fit | PreviousNode | NextNode | ZoomIn | ZoomOut => {
                w.focus(&s.focus, cx);
                s.graph_key(
                    match self {
                        Trace => "f",
                        Arrange => "l",
                        Fit => "home",
                        PreviousNode => "pageup",
                        NextNode => "pagedown",
                        ZoomIn => "+",
                        ZoomOut => "-",
                        _ => unreachable!(),
                    },
                    w,
                    cx,
                );
            }
            Semantic => s.semantic_picker(w, cx),
            FlowSettings => s.workflow_settings(w, cx),
            Check => {
                s.check_graph(true, w, cx);
            }
            Save => s.save_graph(w, cx),
            Run => s.run(w, cx),
            NodeOutput => s.graph_preview(w, cx),
            ChooseResult => {
                let options = s
                    .result_choices()
                    .into_iter()
                    .map(|key| (key.to_owned(), s.result_title(key)))
                    .collect();
                s.show(
                    picker(
                        "结果表",
                        "切换表格",
                        "切换会清空当前搜索和排序。",
                        options,
                        Some(&s.analysis.key),
                        |s, key, w, cx| {
                            s.choose_result(key.clone(), w, cx);
                            Ok(())
                        },
                    ),
                    w,
                    cx,
                );
            }
            SourceRun => {
                s.history.tab = 0;
                s.history.index = s
                    .project()
                    .map_or(0, |p| p.run_history.len().saturating_sub(1));
                s.go(Page::History, w, cx);
            }
            Chart => {
                s.toggle_chart();
                cx.notify();
            }
            Columns => s.choose_columns(w, cx),
            ResultRow | ReviewInfo | RunNodeInfo | LogRow | ArtifactRow => s.activate_row(w, cx),
            PickBar => {
                let options = s.chart_choices().collect();
                s.show(
                    picker(
                        "图表条目",
                        "定位记录",
                        "按当前图表数据定位原表记录。列表也包含小窗口中未展开的条目。",
                        options,
                        None,
                        |s, i, w, cx| {
                            anyhow::ensure!(
                                s.grid.items.position(*i).is_some() && s.grid.job.is_none(),
                                "图表已变化，请重新选择。"
                            );
                            s.select_chart_item(*i, w, cx);
                            Ok(())
                        },
                    ),
                    w,
                    cx,
                );
            }
            CopyRow | CopyJson => s.copy_result(self == CopyJson, cx),
            FlipCenter => {
                s.analysis.flip = !s.analysis.flip;
                cx.notify();
            }
            LoadTable => {
                if let Some(meta) = &s.analysis.quick {
                    s.send(
                        Op::LoadQuickTable,
                        json!({"key":s.analysis.key, "input_sha256":meta["input_sha256"]}),
                        w,
                        cx,
                    );
                } else {
                    s.send(Op::LoadResult, json!({"key":s.analysis.key}), w, cx);
                }
            }
            AllTerms => {
                s.analysis.all_frequencies = !s.analysis.all_frequencies;
                s.rebuild_grid(cx);
                cx.notify();
            }
            Evidence => s.open_evidence(w, cx),
            PreviousHit | NextHit | PreviousEvidenceDoc | NextEvidenceDoc => {
                let key = match self {
                    PreviousHit => "left",
                    NextHit => "right",
                    PreviousEvidenceDoc => "up",
                    NextEvidenceDoc => "down",
                    _ => unreachable!(),
                };
                s.evidence_key(key, false, w, cx);
            }
            CopyEvidence => s.copy_evidence(cx),
            CloseEvidence => s.close_evidence(w, cx),
            EvidenceText => s.evidence_detail(w, cx),
            ExportEvidence => s.export_evidence(w, cx),
            CompareCounts => s.compare_counts(w, cx),
            CompareSources => {
                if let Some(view) = &s.analysis.comparison {
                    let options: Vec<_> = s
                        .comparable_keys()
                        .into_iter()
                        .map(|k| (k.to_owned(), s.result_title(k)))
                        .collect();
                    let form = Form::new(
                        "选择对照来源",
                        vec![
                            Item::pick("left", "左表", field(&view.meta, "left"), options.clone())
                                .required(),
                            Item::pick("right", "右表", field(&view.meta, "right"), options)
                                .required(),
                        ],
                    )
                    .detail("请选择同一次运行的两张不同输出表。切换来源会重新加载对照。")
                    .commit("对照", |s, v, w, cx| {
                        let (left, right) = (field(&v, "left"), field(&v, "right"));
                        anyhow::ensure!(left != right, "左右两侧请选择不同的表格。");
                        let keys = s.comparable_keys();
                        anyhow::ensure!(
                            s.analysis.comparison.is_some()
                                && keys.contains(&left)
                                && keys.contains(&right),
                            "对照来源已变化，请重新打开对照。"
                        );
                        s.load_pair(left.to_owned(), right.to_owned(), w, cx);
                        Ok(())
                    });
                    s.show(form, w, cx);
                }
            }
            SwapCounts => {
                if let Some(view) = &s.analysis.comparison {
                    s.load_pair(
                        field(&view.meta, "right").to_owned(),
                        field(&view.meta, "left").to_owned(),
                        w,
                        cx,
                    );
                }
            }
            FilterChanges => {
                let options = Changes::OPTIONS
                    .into_iter()
                    .map(|scope| (scope, scope.label().to_owned()))
                    .collect();
                let current = s.analysis.comparison.as_ref().map(|v| &v.scope);
                s.show(
                    picker(
                        "查看",
                        "应用筛选",
                        "按两张表的计数变化筛选对照记录。",
                        options,
                        current,
                        |s, scope, w, cx| {
                            s.set_changes(*scope, w, cx);
                            Ok(())
                        },
                    ),
                    w,
                    cx,
                );
            }
            LeftEvidence | RightEvidence => s.count_context(self == LeftEvidence, w, cx),
            ExitCounts => s.exit_counts(w, cx),
            ExportCounts => s.export_counts(w, cx),
            SubmitReview | NewReview => s.new_review(w, cx),
            QuickDetails => s.quick_details(w, cx),
            QuickAdjust => s.quick_form(w, cx),
            QuickTrace => s.quick_trace(w, cx),
            QuickSingles => s.quick_retry(results::QuickRepeat::KeepSingles, w, cx),
            QuickAll => s.quick_retry(results::QuickRepeat::Full, w, cx),
            QuickDraft => s.quick_draft(w, cx),
            ExportQuick => s.export_quick(w, cx),
            EndQuick => s.back_to_corpus(w, cx),
            Export => s.export_form(w, cx),
            RecentExport => s.export_detail(w, cx),
            RunInfo => s.run_detail(w, cx),
            ChooseRun => {
                if let Some(project) = s.project() {
                    let options = project
                        .run_history
                        .iter()
                        .enumerate()
                        .rev()
                        .map(|(i, run)| (i, crate::research::run_name(run, i)))
                        .collect();
                    s.show(
                        picker(
                            "运行",
                            "切换记录",
                            "切换记录后，可继续查看节点、日志和运行产物。",
                            options,
                            Some(&s.history.index),
                            |s, index, w, cx| {
                                s.history.index = *index;
                                s.run_tab(
                                    if s.history.tab == 4 { 3 } else { s.history.tab },
                                    w,
                                    cx,
                                );
                                Ok(())
                            },
                        ),
                        w,
                        cx,
                    );
                }
            }
            RunNodes => s.run_tab(1, w, cx),
            Logs => s.run_tab(2, w, cx),
            Plan => s.run_tab(5, w, cx),
            Artifacts => s.run_tab(3, w, cx),
            PreviewArtifact | FullArtifact => s.read_artifact(self == FullArtifact, w, cx),
            CompareRuns => s.compare_form(w, cx),
            ExportHistory => s.export_history(w, cx),
            FilterReviews => {
                s.history.open_only = !s.history.open_only;
                s.rebuild_grid(cx);
                cx.notify();
            }
            AcceptReview | RejectReview => s.resolve(self == AcceptReview, w, cx),
            NewExperiment => s.new_experiment(w, cx),
            EditExperiment => s.edit_experiment(s.grid.items.selected, w, cx),
            RunExperiment => s.execute_experiment(w, cx),
            ExperimentHistory => {
                if let Some(i) = experiment_run(s) {
                    s.history.index = i;
                    s.history.tab = 0;
                    s.go(Page::History, w, cx);
                }
            }
            RefreshModels => s.send(Op::ListModels, json!({}), w, cx),
            FilterModels => {
                let choices = crate::models::filters()
                    .into_iter()
                    .map(|(title, filter)| (filter, title.to_owned()))
                    .collect();
                s.show(
                    picker(
                        "模型类别",
                        "筛选",
                        "只改变模型中心的显示范围，不会安装或移除任何文件。",
                        choices,
                        Some(&s.models.filter),
                        |s, filter, _, cx| {
                            s.models.filter = *filter;
                            reset(&s.scroll);
                            cx.notify();
                            Ok(())
                        },
                    ),
                    w,
                    cx,
                );
            }
            ChooseModelInfo | VerifyOtherModel | RemoveUserModel | OfflineModel | RepairModel => {
                let options: Vec<_> = textflow_models::catalog()
                    .iter()
                    .filter(|m| self.eligible_model(s, &m.id))
                    .map(|m| (m.id.clone(), m.name.clone()))
                    .collect();
                let (verb, detail) = match self {
                    ChooseModelInfo => (
                        "查看详情",
                        "选择模型或加速包，查看本地状态、文件来源和许可。",
                    ),
                    VerifyOtherModel => ("开始校验", "选择本机文件。完整性校验可能需要一些时间。"),
                    RemoveUserModel => (
                        "核对副本",
                        "仅列出用户库中的副本。下一步会先显示移除确认框。",
                    ),
                    OfflineModel => (
                        "选择文件",
                        "选择缺失或需要修复的模型。下一步请选择完整模型文件夹内的 config.json。",
                    ),
                    RepairModel => (
                        "核对下载信息",
                        "仅列出用户库缺失或需要修复的模型。下一步请核对来源和许可，手动确认后才会联网。",
                    ),
                    _ => unreachable!(),
                };
                s.show(
                    picker(
                        "模型或加速包",
                        verb,
                        detail,
                        options,
                        None,
                        move |s, id, w, cx| {
                            anyhow::ensure!(
                                self.eligible_model(s, id),
                                "当前模型状态已变，请刷新模型清单后重试。"
                            );
                            let m = model(id)?;
                            match self {
                                ChooseModelInfo => s.model_detail(m, w, cx),
                                VerifyOtherModel => s.verify_model(m, w, cx),
                                RemoveUserModel => s.remove_model(m, w, cx),
                                RepairModel => s.review_model(m, None, w, cx),
                                OfflineModel => s.choose_files(
                                    crate::files::Kind::Model,
                                    move |s, paths, w, cx| {
                                        if let Some(source) = paths.into_iter().next() {
                                            s.review_model(m, Some(source), w, cx)
                                        }
                                    },
                                    w,
                                    cx,
                                ),
                                _ => unreachable!(),
                            }
                            Ok(())
                        },
                    ),
                    w,
                    cx,
                );
            }
            ModelInfo | VerifyModel => {
                if let Ok(m) = model(BGE) {
                    if self == ModelInfo {
                        s.model_detail(m, w, cx);
                    } else {
                        s.verify_model(m, w, cx);
                    }
                }
            }
            ModelFolder => s.pick_model_root(w, cx),
            ResetModelFolder => s.review_model_root(None, w, cx),
            Accelerator | OfflineAccelerator => {
                if let Ok(m) = model(ACCELERATOR) {
                    if self == Accelerator {
                        s.review_model(m, None, w, cx);
                    } else {
                        s.choose_files(
                            crate::files::Kind::Accelerator,
                            move |s, paths, w, cx| {
                                if let Some(file) = paths.into_iter().next() {
                                    s.review_model(m, Some(file), w, cx);
                                }
                            },
                            w,
                            cx,
                        );
                    }
                }
            }
            Theme | Material | Motion => s.show(appearance_picker(s, self), w, cx),
            Sidebar => {
                s.prefs.compact = !s.prefs.compact;
                s.save_preferences(cx);
            }
            Threads => {
                let options = [0u8, 1, 2, 4, 6, 8, 12, 16, 32]
                    .into_iter()
                    .map(|n| {
                        (
                            n,
                            if n == 0 {
                                "自动".to_owned()
                            } else {
                                n.to_string()
                            },
                        )
                    })
                    .collect();
                s.show(
                    picker(
                        "计算线程",
                        "保存设置",
                        "线程上限在重启应用后生效。自动模式最多使用 16 个线程。",
                        options,
                        Some(&s.prefs.threads),
                        |s, v, _, cx| {
                            s.prefs.threads = *v;
                            s.save_preferences(cx);
                            Ok(())
                        },
                    ),
                    w,
                    cx,
                );
            }
            InferenceBackend => s.locate_setting(w, cx),
            RunMode => {
                let options = vec![
                    (false, "完整复算".to_owned()),
                    (true, "增量运行".to_owned()),
                ];
                s.show(
                    picker(
                        "运行方式",
                        "应用",
                        "仅影响本次会话的当前工作流，不会立即运行。",
                        options,
                        Some(&s.graph.incremental),
                        |s, v, _, cx| {
                            s.graph.incremental = *v;
                            cx.notify();
                            Ok(())
                        },
                    ),
                    w,
                    cx,
                );
            }
            Shortcuts => {
                s.scroll.scroll_to_bottom();
                cx.notify();
            }
            Finder => s.open_finder(w, cx),
            Monitor => s.open_monitor(w, cx),
            ReserveMemory => {
                s.open_monitor(w, cx);
                if let Some(panel) = &s.monitor.panel {
                    panel.input.update(cx, |input, cx| input.focus(w, cx));
                    cx.notify();
                }
            }
            ResetReserve => {
                let current = s.prefs.reserve_mib;
                let form = Form::new(
                    "恢复默认内存预留？",
                    vec![Item::note(
                        "当前自定值",
                        format!("{} MiB", current.unwrap_or_default()),
                    )],
                )
                .detail("确认后删除自定值，重新使用环境变量或自动预留，并打开性能监控查看预算。")
                .commit("确认恢复", move |s, _, w, cx| {
                    anyhow::ensure!(
                        s.prefs.reserve_mib == current && current.is_some(),
                        "内存预留已变化，请重新核对。"
                    );
                    s.open_monitor(w, cx);
                    anyhow::ensure!(
                        s.monitor.panel.is_some(),
                        "请先关闭其他窗口再打开性能监控。"
                    );
                    s.reserve_change(true, w, cx);
                    Ok(())
                });
                s.show(form, w, cx);
            }
            InstallPlugin => s.pick_plugin(w, cx),
            ExamplePlugin => s.inspect_example(w, cx),
            PluginInfo | PluginToggle => {
                let options: Vec<_> =
                    s.ws.wasm_plugins
                        .iter()
                        .filter(|p| !p["path"].is_string() && !field(p, "sha256").is_empty())
                        .map(|p| {
                            let manifest = &p["manifest"];
                            let id = field(p, "sha256");
                            (
                                id.to_owned(),
                                format!(
                                    "{} · v{} · {} · {}",
                                    field(manifest, "name"),
                                    field(manifest, "version"),
                                    crate::clip(id, 12),
                                    if p["enabled"] == true {
                                        "启用"
                                    } else {
                                        "停用"
                                    }
                                ),
                            )
                        })
                        .collect();
                s.show(
                    picker(
                        "表格插件",
                        if self == PluginToggle { "核对开关" } else { "查看详情" },
                        "选择要核对的已安装插件。",
                        options,
                        None,
                        move |s, id, w, cx| {
                            let plugin =
                                s.ws.wasm_plugins
                                    .iter()
                                    .find(|p| field(p, "sha256") == id && !p["path"].is_string())
                                    .ok_or_else(|| {
                                        anyhow::anyhow!("未找到该插件，请刷新项目后重试。")
                                    })?;
                            if self == PluginToggle {
                                let enabled = plugin["enabled"] == true;
                                let verb = if enabled { "停用插件" } else { "启用插件" };
                                let manifest = &plugin["manifest"];
                                let detail = format!("{} · v{}\nSHA-256  {id}\n更改会影响使用此插件的项目。确认后生效。",
                                    field(manifest,"name"),field(manifest,"version"));
                                let title = if enabled { "确认停用插件？" } else { "确认启用插件？" };
                                s.ask(Question::new(title,detail,verb),
                                    Confirm::Submit(Op::SetPluginEnabled,json!({"sha256":id,"enabled":!enabled})),w,cx);
                            } else {
                                s.plugin_info(plugin.clone(), w, cx);
                            }
                            Ok(())
                        },
                    ),
                    w,
                    cx,
                );
            }
            WorkspaceFolder => cx.open_with_system(&s.workspace_dir),
            RefreshWorkspace => s.send(Op::LoadWorkspace, json!({}), w, cx),
            Guide | HowFirst | HowOwnData | HowImport | HowOffline | HowDictionary
            | HowSampling | HowKeywords | HowCompare | HowCluster | HowReading | HowCompute
            | HowModels | HowMemory => {
                s.open_guide(w, cx);
                if let (Some(g), Some(topic)) = (&s.guide, self.guide_topic()) {
                    g.input
                        .update(cx, |input, cx| input.set_value(topic, w, cx));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BGE, Page, TASKS, Task, model};
    use crate::{Workspace, model::DICTIONARIES};
    use std::collections::HashSet;

    #[test]
    fn search_catalog_covers_pages_and_uses_real_dictionary_and_model_ids() {
        let mut titles = HashSet::new();
        for task in TASKS {
            assert!(titles.insert(task.title()), "duplicate {task:?}");
            assert!(!task.aliases().trim().is_empty());
            assert!((30..=60).contains(&task.how().chars().count()), "{task:?}");
        }
        for page in Page::ALL {
            assert!(TASKS.iter().any(|t| t.page() == page), "{page:?}");
        }
        let kinds = TASKS
            .iter()
            .filter_map(|t| t.dictionary())
            .collect::<HashSet<_>>();
        assert_eq!(kinds, HashSet::from(DICTIONARIES));
        assert!(model(BGE).is_ok());
    }

    #[test]
    fn never_choose_a_project_by_list_position_or_name_prefix() {
        let ws = Workspace {
            recent_projects: ["personal", "project-open-patents-02"]
                .map(|id| crate::model::Summary {
                    id: id.into(),
                    name: "示例 01 - 我的论文".into(),
                    description: String::new(),
                    path: Default::default(),
                    updated_at: String::new(),
                    document_count: 0,
                    run_count: 0,
                })
                .into(),
            ..Default::default()
        };
        assert_eq!(Task::PaperLesson.lesson_id(&ws), None);
        assert_eq!(
            Task::PatentLesson.lesson_id(&ws),
            Some("project-open-patents-02")
        );
        assert_eq!(Task::MixedLesson.lesson_id(&ws), None);
        assert!(!Task::Practice.needs_project());
        assert_eq!(Task::Practice.lesson(), None);
        for reference in [Task::PaperLesson, Task::PatentLesson, Task::MixedLesson] {
            assert!(reference.title().starts_with("参考流程"));
            assert!(reference.how().contains("进入"));
        }
    }

    #[test]
    fn project_switches_protect_drafts_and_ephemeral_statistics() {
        for &task in TASKS {
            if task.opens_project() {
                assert!(task.requires_saved(), "{task:?}");
                assert!(!task.keeps_quick(), "{task:?}");
            }
        }
        assert!(Task::NewProject.opens_project());
        assert!(Task::OpenProject.opens_project());
        assert!(!Task::OpenProject.needs_project());
        assert!(!Task::NewProject.needs_project());
        assert_eq!(Task::InferenceBackend.page(), Page::Settings);
        assert!(!Task::InferenceBackend.needs_project());
        assert!(Task::Duplicate.needs_project());
        assert!(Task::Backup.requires_saved());
        assert!(!Task::Save.requires_saved());
        assert!(Task::Run.needs_project());
        assert!(Task::ExportQuick.keeps_quick());
        assert!(Task::Monitor.keeps_quick());
        assert!(Task::ReserveMemory.keeps_quick());
        assert!(Task::ResetReserve.keeps_quick());
        assert!(Task::DeleteProject.needs_project());
        assert!(Task::DeleteProject.requires_saved());
        assert!(!Task::DeleteProject.keeps_quick());
    }

    #[test]
    fn returning_to_history_keeps_the_chosen_run_for_export_and_inspection() {
        let runs = ["first", "second", "latest"];
        for (selected, expected) in [(0, "first"), (1, "second"), (2, "latest"), (3, "latest")] {
            let mut history = crate::research::History {
                index: selected,
                tab: 3,
                ..Default::default()
            };
            super::enter_history(&mut history, runs.len());
            assert_eq!(runs[history.index], expected);
            assert_eq!(history.tab, 0);
            super::enter_history(&mut history, 0);
            assert_eq!(history.index, 0);
        }
    }

    #[test]
    fn every_grid_has_its_own_search_and_sort_actions() {
        for page in Page::ALL {
            let count = usize::from(matches!(
                page,
                Page::Corpus
                    | Page::Dictionary
                    | Page::Results
                    | Page::History
                    | Page::Reviews
                    | Page::Experiments
            ));
            let on_page = TASKS.iter().filter(|t| t.page() == page);
            assert_eq!(
                on_page.clone().filter(|t| t.grid_search()).count(),
                count,
                "{page:?}"
            );
            assert_eq!(on_page.filter(|t| t.grid_sort()).count(), count, "{page:?}");
        }
        for &task in TASKS {
            if task.grid_search() || task.grid_sort() {
                assert!(task.needs_project());
                assert_ne!(task.grid_search(), task.grid_sort());
                assert_eq!(task.keeps_quick(), task.page() == Page::Results);
            }
        }
    }

    #[test]
    fn reference_controls_and_import_decisions_do_not_switch_projects() {
        for task in [
            Task::ReadTutorial,
            Task::TuneTutorial,
            Task::CompareTutorial,
            Task::ConfirmImport,
            Task::CancelImport,
            Task::DropFiles,
            Task::PasteFiles,
        ] {
            assert!(task.needs_project());
            assert!(!task.opens_project());
            assert!(!task.keeps_quick());
            assert_eq!(task.lesson(), None);
        }
    }

    #[test]
    fn contextual_help_keeps_the_current_page_and_has_a_bundled_chapter() {
        let books = [
            include_str!("../../../../docs/native-start.md"),
            include_str!("../../../../docs/workflow-parameters.md"),
            include_str!("../../../../docs/yake.md"),
            include_str!("../../../../docs/compute.md"),
            include_str!("../../../../docs/model-center.md"),
            include_str!("../../../../docs/resources.md"),
        ];
        let mut topics = HashSet::new();
        for &task in TASKS {
            let Some(topic) = task.guide_topic() else {
                continue;
            };
            assert!(topics.insert(topic), "{task:?}");
            assert!(task.how().contains(topic), "{task:?}");
            assert!(!task.needs_project() && task.keeps_quick(), "{task:?}");
            assert!(
                books
                    .iter()
                    .any(|book| book.lines().any(|line| line.starts_with('#')
                        && line.trim_start_matches('#').trim() == topic)),
                "没有对应的指南章节 · {topic}"
            );
        }
        assert!(topics.contains("第一次做分析"));
        assert!(topics.contains("词表为什么没有命中"));
        assert!(topics.contains("按任务选择模型"));
    }

    #[test]
    fn pickers_never_preselect_an_arbitrary_target() {
        let choose = |selected: Option<&u8>| {
            super::picker(
                "模型或加速包",
                "核对副本",
                "",
                vec![(4u8, "A".into()), (9u8, "B".into())],
                selected,
                |_, _, _, _| Ok(()),
            )
        };
        for initial in [None, Some(&7)] {
            let form = choose(initial);
            assert!(form.fields[0].required);
            assert!(form.fields[0].value.is_empty());
        }
        assert_eq!(choose(Some(&9)).fields[0].value, "1");
    }

    #[test]
    fn evidence_and_branch_commands_operate_only_in_their_context() {
        for &task in TASKS {
            if task.evidence_action() || task.comparison_action() {
                assert_eq!(task.page(), Page::Results);
                assert_ne!(task.evidence_action(), task.comparison_action());
            }
        }
        assert!(Task::PreviousHit.evidence_action());
        assert!(Task::NextEvidenceDoc.evidence_action());
        assert!(Task::RightEvidence.comparison_action());
        assert!(Task::CompareSources.comparison_action());
        assert!(Task::ExitCounts.comparison_action());
        assert!(!Task::Evidence.evidence_action());
    }
}
