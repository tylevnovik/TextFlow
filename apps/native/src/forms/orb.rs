//! Describe the rendered field, without revealing it through F2 or reading a draft.
use super::*;

impl Editor {
    pub(crate) fn orb_explain(&self, key: &str) -> Option<(String, String)> {
        self.form
            .orb_description(key, self.chooser.as_ref().map(Chooser::orb_query))
    }

    pub(crate) fn orb_focused_field(&self, w: &Window, cx: &App) -> Option<String> {
        // A chooser replaces the form. Never look through it to an old input.
        if let Some(chooser) = &self.chooser {
            let (i, _) = chooser.orb_query();
            return (chooser.orb_focused(w, cx) && self.form.visible(i))
                .then(|| self.form.orb_key(i));
        }
        if self
            .library_input(0)
            .is_some_and(|i| i.focus_handle(cx).is_focused(w))
        {
            return Some(self.form.orb_key(0));
        }
        self.controls.iter().enumerate().find_map(|(i, control)| {
            let focused = match control {
                Control::Line(input) => input.focus_handle(cx).is_focused(w),
                Control::Multi(input, _) => input.focus_handle(cx).is_focused(w),
                Control::Table(table) => table.orb_focused(w, cx),
                Control::Other => false,
            };
            (focused && self.form.visible(i)).then(|| self.form.orb_key(i))
        })
    }
}

impl Form {
    // Notes have no key. Keep their hit targets local to this form and leave
    // the original field keys (including those used by F2) untouched.
    pub(crate) fn orb_key(&self, i: usize) -> String {
        let key = &self.fields[i].key;
        if key.is_empty() || key.starts_with('@') || self.fields[..i].iter().any(|f| f.key == *key)
        {
            format!("@{i}")
        } else {
            key.clone()
        }
    }

    pub(super) fn orb_mark_field(&self, i: usize, row: Div, studio: &Studio) -> Div {
        // Keep the output counts legible when the assistant is open above
        // a comparison. The ordinary form still owns scrolling and focus.
        let row = if self.has_role(FormRole::ComponentVersion)
            && matches!(self.fields[i].key.as_str(), "keep" | "retained" | "replace")
        {
            studio.orb_form_action(row)
        } else if self.has_role(FormRole::RunComparison)
            && matches!(
                self.fields[i].field_role,
                FieldRole::ArtifactCounts | FieldRole::RunChanges
            )
        {
            studio.orb_exclusion(row.relative())
        } else {
            row
        };
        if studio.orb_inspecting()
            || studio.orb_touring()
            || studio.reference_marks_field(i)
            || studio.editor.as_ref().and_then(Editor::coach_index) == Some(i)
            || studio.orb_needs_field(|| self.orb_key(i))
            || studio
                .orb_focused_key()
                .is_some_and(|key| key == self.orb_key(i))
        {
            studio.orb_mark(
                row.relative(),
                crate::coach::Subject::Field(self.orb_key(i)),
            )
        } else {
            row
        }
    }

    fn orb_description(
        &self,
        key: &str,
        chooser: Option<(usize, bool)>,
    ) -> Option<(String, String)> {
        let i = if let Some(index) = key.strip_prefix('@') {
            index.parse::<usize>().ok()?
        } else {
            self.fields.iter().position(|f| f.key == key)?
        };
        let item = self.fields.get(i)?;
        if self.orb_key(i) != key || !self.visible(i) || chooser.is_some_and(|(at, _)| at != i) {
            return None;
        }
        let mut title = item.label.clone();
        if let Some(slot) = item.key.strip_prefix("required-")
            && let Some(source) = i.checked_sub(1).map(|n| &self.fields[n])
            && source.key.strip_prefix("source-") == Some(slot)
        {
            title = format!("{} · {title}", source.label);
        }
        if title.trim().is_empty() {
            title = format!("第 {} 项", i + 1);
        }
        let mut context = vec![self.title.as_str()];
        if let Some(tab) = self.node_tab(i) {
            context.push(tab);
            if let Some(section) = (0..=i)
                .rev()
                .filter(|&n| self.visible(n))
                .find_map(|n| self.section(n))
            {
                context.push(section);
            }
        }
        if item.required {
            context.push("必填");
        }
        let mut lines = vec![context.join(" · ")];
        let hint = item.current_hint().trim();
        if !item.hint.trim().is_empty() && item.hint.trim() != hint {
            lines.push(item.hint.trim().to_owned());
        }
        if !hint.is_empty() {
            lines.push(hint.to_owned());
        }
        if let Some(purpose) = self.orb_purpose(item) {
            lines.push(purpose.to_owned());
        }
        if let Some((_, multi)) = chooser {
            title.push_str(" · 搜索候选值");
            lines.push(
                if multi {
                    "输入关键词筛选候选值。用方向键移动，按 Enter 勾选，按 Ctrl + Enter 确认选择。"
                } else {
                    "输入关键词筛选候选值。用方向键移动，按 Enter 选中一项，按 Esc 返回。"
                }
                .to_owned(),
            );
        } else if lines.len() == 1 {
            lines.push(item.orb_instruction().to_owned());
        }
        Some((title, lines.join("\n")))
    }

    // A key such as "delimiter" or "name" has different meanings on different
    // forms. Match the owning form, never a draft, file path or option value.
    /// Purpose and an observable consequence for the most common first-run
    /// parameters. A parameter key is only meaningful on its owning node.
    pub(crate) fn orb_node_tip(&self, key: &str) -> Option<(&'static str, &'static str)> {
        Some(match (self.node_kind()?, key) {
            ("filter_terms", "min_term_frequency") => (
                "这是一个词在这条路径的全部文档中至少要出现的次数。",
                "设为 3 时，只出现一两次的词会被滤掉。同一篇里的重复也计数。",
            ),
            ("filter_terms", "min_document_frequency") => (
                "这个数看词在多少篇不同文档里出现。一个词在同一篇出现十次，也只算一篇。",
                "若设为 2，只在一篇里反复出现的词就会被滤掉。",
            ),
            ("filter_terms", "min_token_length") => (
                "词长按字符计算。普通词短于这个值会被滤掉，受保护的短语不受下限影响。",
                "例如设为 2 时，普通单字词会被滤掉，「地铁」仍能通过长度检查。",
            ),
            ("filter_terms", "max_token_length") => (
                "这是允许保留的最长词项，按字符数计算。填 0 表示不限。",
                "例如设为 3 时，四个字的「轨道交通」也会被滤掉。需要保留长专名时先核对这里。",
            ),
            ("filter_terms", "filter_numeric_tokens") => (
                "开启会滤掉只由数字组成的词，例如分词得到的「2025」。",
                "研究年份或编号的用词时，可以关掉它。单独映射的年份字段不受影响。",
            ),
            ("cooccurrence_analysis", "cooccurrence_window") => (
                "按窗口统计时，这个数决定每次连续看几个词。窗口沿着过滤后保留的词向前移动。",
                "设为 2 时，只有过滤后相邻的两个词才算共现。用「查语境」核对它们在原文里是否也相邻。",
            ),
            ("cooccurrence_analysis", "min_cooccurrence") => (
                "这是词对至少要共同出现的次数，和单个词的总词频不同。",
                "设为 2 时，只共同出现一次的词对就不再列出。",
            ),
            ("keyword_extraction", "top_k_per_doc") => (
                "每篇文档分别给关键词排序，这个数决定最多保留前几名。",
                "例如设为 3 时，各篇只保留前三名。到关键词表按文档编号核对排名。",
            ),
            ("keyword_extraction", "top_k_project") => (
                "这里限制整个项目的关键词数量，和每篇各保留几个词是两件事。",
                "看关键词表时先核对范围。要精简项目的总体主题，可调低这里的上限。",
            ),
            _ => return None,
        })
    }

    fn orb_purpose(&self, item: &Item) -> Option<&'static str> {
        let key = item.key.as_str();
        if key == "backend" && (self.node.is_some() || self.has_role(FormRole::SemanticSettings)) {
            return Some(match item.value.as_str() {
                "specialized_gpu" => {
                    "优先使用 FP16 协作矩阵，设备不支持时用 FP32 分块。可在「运行记录 → 计划」核对实际精度。初始化失败时可改回 RTen。"
                }
                "specialized_q8" => {
                    "只对 BGE Small 和 MiniLM 的 FP32 权重额外量化。可能改变排序或类别，建议与原引擎对照。"
                }
                "specialized" => {
                    "按模型选择专用 CPU 算子。INT8 逐词元量化可能影响排序或实体范围，建议先用少量文档复核。"
                }
                "directml" => textflow_core::semantic::Backend::RETIRED_MESSAGE,
                "ort" => "请在模型中心安装 ONNX Runtime CPU 加速包 ort-cpu-x64。",
                "inherit" => "沿用同一组文本向量的推理引擎。没有可沿用的值时使用 RTen CPU。",
                _ => {
                    "第一次运行可以保留默认值。用同一批文档对照结果，再决定是否换用专用 CPU 或 Vulkan GPU。"
                }
            });
        }
        if self.node.is_some() {
            if let Some((meaning, example)) = self.orb_node_tip(key) {
                return Some(if item.current_hint().trim().is_empty() {
                    meaning
                } else {
                    example
                });
            }
            // Node titles are user-defined. Preserve their own parameter hints.
            return (key == "_label").then_some(
                "这个名称显示在画布上。若有两条分析路径，可以分别命名为「保留短语」和「普通分词」，方便对照结果。",
            );
        }
        let role = self.role();
        if matches!(item.kind, Kind::Info) {
            return note_purpose(role, item.field_role);
        }
        Some(match (role, key) {
            (
                FormRole::NewProject | FormRole::ProjectFromTemplate | FormRole::ProjectSettings,
                "name",
            ) => {
                "建议写清材料和时间范围，例如「城市公共交通条例 · 2024」。以后可以在「项目设置」里改名。"
            }
            (
                FormRole::NewProject | FormRole::ProjectFromTemplate | FormRole::ProjectSettings,
                "description",
            ) => {
                "可留空。建议记下语料来源和想回答的问题，例如「哪些条文提到了轨道交通？」保存后可在项目详情中查看。"
            }
            (FormRole::NewProject, "starter") => {
                "想导入自己的资料后直接试跑，可勾选以带入基础流程和词表。想自己添加节点和规则，就保持关闭。"
            }
            (FormRole::DuplicateProject, "name") => {
                "给副本起一个与原项目不同的名称。对照两种处理方法时，可在原名后注明改了哪一步。"
            }
            (FormRole::SaveTemplate, "name") => {
                "下次从模板创建项目时会用这个名字查找。可写明适用的材料和处理方法，例如「法规条文 · 清洗与词频」。"
            }
            (FormRole::SaveTemplate, "description") => {
                "建议写清所需列名、采用的词表和流程用途，方便下次判断能否复用。"
            }
            (FormRole::ChooseTemplate, "template") => {
                "新项目会沿用模板的导入配置、词表和工作流。文档与运行记录保持为空，需要另行导入语料。"
            }

            (FormRole::ReaderOptions, "text_unit") => {
                "一篇文档是一次单独统计的单位。例如一个人写了三行意见，按行读会算成三篇。想让每个人只算一篇，就按实际的分隔方式来读。"
            }
            (FormRole::ReaderOptions, "json_path") => {
                "JSON 可以在一条信息里再放一份清单。每一层都可以有自己的名字。这里要选的是逐篇列出原文的那一层。点「重新预览」核对篇数和第一条内容。"
            }
            (FormRole::ReaderOptions, "filename_as_title") => {
                "文件名可以帮你在结果里辨认来源。设置后再看「正文来源」，检查是否把文件名也拼进了要分析的文字。"
            }
            (FormRole::ReaderOptions, "worksheet") => {
                "默认读取第一张工作表。如果第一页是说明或汇总，请改选每行一篇文档的明细表，再点「重新预览」。"
            }
            (FormRole::ReaderOptions, "delimiter") => {
                "它决定每行如何拆成列。若标题和正文挤在一列，先检查文件用逗号还是制表符分列，改选后点「重新预览」。"
            }
            (FormRole::ReaderOptions, "header_row") => {
                "找到写着「标题」「摘要」等列名的那一行。若前几行是说明文字，在这里指定真正的表头行。"
            }
            (FormRole::Mapping, "body") => {
                "这些列会按填写顺序组成每篇文档的正文，供后续分词。点「更新预览」核对拼接结果，确认导入后才写入项目。"
            }
            (FormRole::Mapping, "delimiter") => {
                "它决定两段正文之间插入什么。例如用换行隔开标题和摘要，方便在预览中核对两段内容。"
            }
            (FormRole::Mapping, "skip_empty") => {
                "拼接多列时略过没有内容的字段。例如标题、摘要、关键词中只有摘要为空，勾选后标题与关键词之间只留一个分隔符。"
            }
            (FormRole::Mapping, k) if k.starts_with("source-") => match item.field_role {
                FieldRole::Year => {
                    "选择记录年份的列，供按年统计使用。先核对它指发表年、公布年还是其他年份。没有对应列时可选「不映射」。"
                }
                FieldRole::Title => {
                    "选择文章标题所在的列，方便从结果找到原文。若还要让标题参与分词，请把它加入「正文列与拼接顺序」。"
                }
                FieldRole::Institution => {
                    "选择记录作者单位、发布机关等机构名称的列，供机构与关键词、主题分析使用。预览时检查名称是否完整。"
                }
                FieldRole::Body => {
                    "选择存放文章内容的原始列。若还要合并标题或摘要，请在「正文列与拼接顺序」里按行填写。"
                }
                FieldRole::DocumentId => {
                    "选择能对应到原始记录的编号列，方便从导入的文档追溯来源。留意预览中前导零是否完整。"
                }
                _ => {
                    "选择文件里对应的原始列。没有相应信息可选「不映射」。改选列名会清除这项的原模板别名。"
                }
            },
            (FormRole::Mapping, k) if k.starts_with("required-") => {
                "勾选后，导入时必须提供这项信息。若有些材料缺少这项信息，建议先保留为可选，再更新预览核对。"
            }
            (FormRole::LoadMapping, "index") => {
                "通用模板可跨项目使用，项目规格属于当前项目。点「加载并预览」后，先核对列名和正文是否匹配这批文件。"
            }
            (FormRole::SaveSpec, "name") => {
                "给当前项目的字段映射、正文拼接和去重规则取名，方便下次导入同一来源的文件时复用。"
            }
            (FormRole::SaveMapping, "name") => {
                "给这套字段映射与正文拼接方式取名，其他项目也能载入。可用「来源 + 列结构」区分模板。"
            }
            (FormRole::DocumentEditor, "title") => {
                "用简短的标题标识这篇材料，方便在语料库中查找，或从结果回看原文。"
            }
            (FormRole::DocumentEditor, "raw_text") => {
                "在这里粘贴一篇文档中要分析的文字。保存后重新运行工作流，结果才会反映正文的变化。"
            }
            (FormRole::DocumentEditor, "year") => {
                "按年份统计词项时会用到它。填写年份数字，例如 2025，范围为 1 至 9999。年份未知可留空。"
            }
            (FormRole::DocumentEditor, "institution") => {
                "填写材料对应的单位，供机构与关键词、主题分析使用。建议同一单位统一写法，方便汇总。"
            }
            (FormRole::NewSheet, "kind") => {
                "先确定要怎样处理词项。例如，过滤常见虚词可选「停用词」，想让多字词保持完整可选「短语保护」。"
            }
            (FormRole::NewSheet, "name") => {
                "可按来源或用途命名，例如「交通短语」，方便区分同类词表和单独停用。"
            }
            (FormRole::AddEntry | FormRole::EditEntry, "source")
                if item.field_role == FieldRole::Regex =>
            {
                "填写要匹配的文本模式。例如 [0-9]+ 匹配一串数字。请先用少量样本检查匹配范围。"
            }
            (FormRole::AddEntry | FormRole::EditEntry, "source") => {
                "填写原文中实际出现的词或短语。词表类型决定处理方式，例如把「机器学习」加入短语保护表可让它保留为一个词。"
            }
            (FormRole::AddEntry | FormRole::EditEntry, "target")
                if item.field_role == FieldRole::Regex =>
            {
                "填写匹配成功后要换成的文字。留空会删除匹配到的内容。"
            }
            (FormRole::AddEntry | FormRole::EditEntry, "target") => {
                "填写希望保留的统一写法。例如将「AI」归并到「人工智能」时，这里填「人工智能」。"
            }
            (FormRole::AddEntry | FormRole::EditEntry, "notes") => {
                "可记下这条规则的理由、出处或需要留意的例外，便于以后复核。"
            }
            (FormRole::AddEntry | FormRole::EditEntry, "enabled") => {
                "关闭即可保留词条、暂停使用这条规则。需要恢复时，请同时检查所属词表是否启用。"
            }

            (FormRole::NodeLibrary, "kind") => {
                "搜「分词」或「词频」，选左边的节点，右边会显示它的输入和输出。点「添加到画布」才会加进流程。"
            }
            (FormRole::NodeLibrary, "label") => {
                "可留空。若同一种节点有多个，给每个起个易辨认的名字，例如「去重前词频」「去重后词频」。"
            }
            (FormRole::WorkflowInput, "range") => {
                "点「应用到草稿」后按 Ctrl + K，核对工作流会读入多少篇文档。"
            }
            (FormRole::WorkflowSettings, "active") => {
                "切换前先保存当前工作流的改动。若要复制另一条流程，先切换到它，再打开设置另存。"
            }
            (FormRole::WorkflowSettings, "title") => {
                "用它区分同一项目中的多条流程。勾选另存时，这里填写的是新副本的名称。"
            }
            (FormRole::CompareRuns, "left_run_id") => {
                "选一次运行作参照，例如修改词表之前的结果。变化量按「对照值减去基准值」计算。"
            }
            (FormRole::CompareRuns, "right_run_id") => {
                "选择与基准不同的运行，例如修改词表之后的结果。变化量为正表示这次的数值更大。"
            }
            (FormRole::SemanticTask, "preset") => {
                "先按问题选任务，例如想找相似文章可选「查重与近邻」。下一步确认输入与模型，标有「内置」的模型可离线使用。"
            }
            (FormRole::QuickExport, "scope") => {
                "选「仅当前表」会保存整张表，搜索不会减少导出的行数。「汇总」不含逐篇记录。「完整复核」包含明细，分享前请检查内容。"
            }
            (FormRole::RunExport | FormRole::HistoryExport | FormRole::QuickExport, k) => {
                return export_purpose(k);
            }
            (FormRole::QuickOptions, k) => return quick_purpose(k),
            _ => return None,
        })
    }
}

fn export_purpose(key: &str) -> Option<&'static str> {
    Some(match key {
        "scope" => {
            "需要正在查看的表时，选「包含当前表」或「仅当前表」。严格复制会保留原流程的输出范围，可能缺少当前表。"
        }
        "json" => "只保存所选表的数据。选择完整复核时 JSON 还会保留分析参数、输入摘要和逐篇明细。",
        "xlsx" => {
            "想在 Excel 查看所选表的全部行，可选工作簿。可同时选择多种格式，文件会保存到项目的 exports 目录。"
        }
        "csv" => {
            "每张数据表单独保存，适合用其他工具继续分析。若要查看 HTML 报告省略的行，也可同时导出 CSV。"
        }
        "png" => {
            "需要把图表插入报告或幻灯片时选这一项。图表取决于本次运行可用的数据，保留数值还需选 CSV 或 Excel。"
        }
        "html" => "用浏览器打开报告，快速查看图表和摘要。",
        "include_audit" => {
            "想追查某个词为什么被替换、某列如何修改时勾选。分享文件前请核对这些明细。"
        }
        "from_snapshot" => {
            "勾选后使用本次保存的数据表重建，无需重跑。选择自动补齐时，原输出缺少当前表或所选格式也会重建。"
        }
        _ => return None,
    })
}

fn quick_purpose(key: &str) -> Option<&'static str> {
    Some(match key {
        "preview_three" => {
            "先检查人名、地名有没有被拆开。试切结果只代表这几篇，不能直接当作整批材料的结果。"
        }
        "short_reviews" => "如果要对比两种设置，分别导出两张词频表，再看哪些单字和短语多了出来。",
        "dictionary" => {
            "例如，词表可以把简称和全名合在一起计数。关闭这项再算一次，就能对比两种结果。"
        }
        "regex" => {
            "正则替换需要同时勾选「应用项目中已启用的词表」。想对照替换效果，可关闭此项再统计一次。"
        }
        "numbers" => "过滤完全由数字组成的词项。如果年份、数量本身就是研究对象，可保留它们。",
        "keywords" => {
            "在词频之外提取特征词、关键词并统计机构与关键词的关系。只想先看词频时可关闭。"
        }
        "similarity" => {
            "用来找内容相近的文档对，最多列出 200 对。可配合最低相似度筛选需要复核的结果。"
        }
        "clusters" => {
            "分别给文档和词语分组。这里按文档组统计每家机构的篇数。可在下方设置希望分成几组。"
        }
        "min_token_length" => {
            "填正整数。填 2 会过滤单字词。若关心「药」「税」这样的单字，可试填 1。"
        }
        "min_term_frequency" => "填正整数。想先保留只出现一次的词可填 1，若低频词过多再提高门槛。",
        "cooccurrence_window" => {
            "窗口决定相距多远的词可以计为共现。小窗口偏向紧邻搭配，调大可以观察更远的关联。"
        }
        "min_cooccurrence" => {
            "填正整数。填 2 时只出现过一次的词对会被过滤。短语料结果太少时可试填 1。"
        }
        "min_similarity" => {
            "开启相似文档查找后生效。数值越大，保留的文档对越相似，结果过少时可调低。"
        }
        "cluster_k" => "开启聚类后生效。先试较少的组，查看每组的代表词，再决定是否细分。",
        _ => return None,
    })
}

// Read-only rows have no editor key. Match the semantic field within its form.
fn note_purpose(role: &FormRole, field: FieldRole) -> Option<&'static str> {
    Some(match (role, field) {
        (FormRole::Mapping, FieldRole::SourceColumns) => {
            "这是从预览文件里读出的列名。填正文列时可照着写，若列名被挤在一起，请先检查「读取设置」里的列分隔符。"
        }
        (FormRole::QuickDetails, FieldRole::InputFingerprint) => {
            "这串字符由本次计算的输入生成。即使文档相同，换了词表或统计参数，指纹也可能改变。两次结果有出入时，先核对这三项。"
        }
        (FormRole::RunDetails, FieldRole::RunId) => {
            "用于区分每一次执行。要复核结果，建议同时记录运行编号、工作流版本和词表版本。"
        }
        (FormRole::RunDetails, FieldRole::RunScope) => {
            "核对这次运行处理的范围。若两次统计差异很大，先确认输入的文档范围是否相同。"
        }
        (FormRole::RunDetails, FieldRole::WorkflowVersion) => {
            "用来核对两次执行时的工作流配置。版本不同时，可检查参数快照确定哪些设置发生了变化。"
        }
        (FormRole::RunDetails, FieldRole::DictionaryVersion) => {
            "对照两次运行采用的词表，排查词频变化是否与规则调整有关。"
        }
        (FormRole::RunDetails, FieldRole::RequestFile) => {
            "供 TextFlow Compute 复算，包含该次运行的语料和启用的规则。分享前请检查原文与词表内容。"
        }
        (FormRole::RunDetails, FieldRole::Parameters) => {
            "记录这次运行使用的参数。点「定位参数文件」查看当时的设置，方便与当前草稿对照。"
        }
        (FormRole::RunDetails, FieldRole::Timings) => {
            "查看各个处理阶段花了多久，定位耗时较长的步骤。比较两次耗时前也要核对文档数量。"
        }
        (FormRole::WorkflowCheck { .. }, row) => return check_purpose(row),
        (t, FieldRole::ExportDirectory) if t.is_receipt() => {
            "这是本次导出的保存位置。可点「打开文件夹」查看实际生成的文件。"
        }
        (t, FieldRole::MissingFormats) if t.is_receipt() => {
            "核对这次运行是否有可用的数据和输出节点。若缺少格式，可尝试从已保存的数据表重新生成。"
        }
        _ => return None,
    })
}

fn check_purpose(field: FieldRole) -> Option<&'static str> {
    Some(match field {
        FieldRole::ProjectInputs => {
            "比较输入节点选中的篇数与预期是否一致。后面的筛选或抽样还可能改变篇数。若为零，请检查语料和输入范围。"
        }
        FieldRole::MemoryEstimate => {
            "这里按输入范围和启用的词表估算冷启动所需内存。关闭窗口后按 Ctrl + Shift + M，可核对实时资源。"
        }
        FieldRole::ModelRequirements => {
            "检查这条流程会用到哪些本地模型。标有「内置」或「已就绪」的模型可以离线使用，异常时到模型中心校验。"
        }
        FieldRole::FileOutputs => {
            "核对哪些输出节点会生成文件。没有启用文件输出时，结果仍保存在项目中，可稍后从运行记录导出。"
        }
        FieldRole::DisabledNodes => {
            "这些节点不参与本次执行。若缺少预期结果，请检查对应节点及其上游是否启用。"
        }
        FieldRole::ExecutionOrder => {
            "按上游输入和下游输出列出处理顺序。可从前往后检查分析节点是否接到了预期的数据。"
        }
        _ => return None,
    })
}

impl Item {
    fn orb_instruction(&self) -> &'static str {
        match &self.kind {
            Kind::Info => "此项只读。点击右侧的复制按钮可复制完整内容。",
            Kind::Flag => "勾选可启用此选项，再点一次可取消。",
            Kind::Line => "在输入框中填写单行文字。",
            Kind::Multi(_) => "这里可以填写多行文字，按 Enter 换行。",
            Kind::Number(_) => "直接填写数值，或用旁边的加减按钮逐步调整。",
            Kind::Table(_) => "按列填写每一行。可以添加或移除行，内容较多时可翻页编辑。",
            Kind::Combo(_) => "可直接填写，也可以打开候选列表，搜索并选择一项。",
            Kind::Checklist(..) => "打开候选列表，搜索并选择需要的项目。",
            Kind::Cards(_) => "点击卡片选择一种方案。每张卡片下方都列出了对应说明。",
            Kind::Pick(_) if self.expandable => {
                "展开列表，点选一项。也可以按方向键移动，用 Enter 确认。"
            }
            Kind::Pick(_) => "点击下拉菜单，从可用选项中选择一项。",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FieldRole, Form, FormRole, Item};

    #[test]
    fn trial_search_and_input_identity_have_distinct_guidance() {
        let form = Form::new(
            "快速统计 · 7 篇",
            vec![Item::flag("preview_three", "先试切前 3 篇", false)],
        )
        .with_role(FormRole::QuickOptions);
        assert!(
            form.orb_description("preview_three", None)
                .unwrap()
                .1
                .contains("整批")
        );
        let export = Form::new(
            "导出快速统计",
            vec![Item::pick(
                "scope",
                "导出范围",
                "current",
                vec![("current".into(), "仅当前表".into())],
            )],
        )
        .with_role(FormRole::QuickExport);
        assert!(
            export
                .orb_description("scope", None)
                .unwrap()
                .1
                .contains("搜索不会减少")
        );
        assert!(
            super::note_purpose(&FormRole::QuickDetails, FieldRole::InputFingerprint)
                .unwrap()
                .contains("词表")
        );
    }

    #[test]
    fn assistant_distinguishes_vulkan_ort_and_retired_selections() {
        let choices = textflow_core::semantic::backend_choices(true)
            .into_iter()
            .map(|(value, label)| (value.into(), label.into()))
            .collect();
        let mut form = Form::new(
            "主题地图 · 设置",
            vec![Item::pick(
                "backend",
                "推理引擎",
                "specialized_gpu",
                choices,
            )],
        )
        .with_role(FormRole::SemanticSettings);
        let (_, gpu) = form.orb_description("backend", None).unwrap();
        assert!(gpu.contains("FP16") && gpu.contains("FP32") && gpu.contains("运行记录"));
        form.fields[0].value = "directml".into();
        let (_, dml) = form.orb_description("backend", None).unwrap();
        assert!(dml.contains("退役"));
        form.fields[0].value = "ort".into();
        let (_, ort) = form.orb_description("backend", None).unwrap();
        assert!(ort.contains("ort-cpu-x64") && !ort.contains("协作矩阵"));
    }

    #[test]
    fn project_guidance_explains_the_choice_without_echoing_drafts() {
        let form = Form::new(
            "新建项目",
            vec![
                Item::line("name", "项目名称", "私密项目").required(),
                Item::line("description", "研究目标与备注", "私密计划").multi(82.),
                Item::flag("starter", "加入基础工作流和内置词表", false)
                    .hint("默认从空白画布开始。"),
            ],
        )
        .with_role(FormRole::NewProject);
        for (key, example) in [
            ("name", "城市公共交通条例"),
            ("description", "语料来源"),
            ("starter", "基础流程和词表"),
        ] {
            let (_, body) = form.orb_description(key, None).unwrap();
            assert!(body.contains(example));
            assert!(!body.contains("私密"));
        }
        let (_, starter) = form.orb_description("starter", None).unwrap();
        assert!(starter.contains("默认从空白画布开始"));
        let dictionary = Form::new("新建词表", vec![Item::line("name", "词表名称", "")])
            .with_role(FormRole::NewSheet);
        let (_, name) = dictionary.orb_description("name", None).unwrap();
        assert!(name.contains("词表") && !name.contains("项目列表"));
    }

    #[test]
    fn reading_and_mapping_explain_different_delimiters_and_keep_field_hints() {
        let reader = Form::new(
            "读取设置",
            vec![Item::pick("delimiter", "列分隔符", "", vec![])],
        )
        .with_role(FormRole::ReaderOptions);
        let mapping = Form::new(
            "字段映射与正文",
            vec![
                Item::line("delimiter", "字段分隔符", "私密字符").hint("留空则直接拼接。"),
                Item::pick("source-2", "年份", "私密列", vec![])
                    .with_field(FieldRole::column("year")),
                Item::flag("required-2", "此列必填", false),
                Item::pick("source-3", "机构", "私密列", vec![])
                    .with_field(FieldRole::column("institution")),
            ],
        )
        .with_role(FormRole::Mapping);
        let (_, split) = reader.orb_description("delimiter", None).unwrap();
        let (_, join) = mapping.orb_description("delimiter", None).unwrap();
        assert!(split.contains("拆成列") && !split.contains("正文之间"));
        assert!(join.contains("正文之间") && join.contains("留空则直接拼接"));
        let (_, source) = mapping.orb_description("source-2", None).unwrap();
        assert!(
            source.contains("按年统计") && source.contains("不映射") && source.contains("公布年")
        );
        let (_, institution) = mapping.orb_description("source-3", None).unwrap();
        assert!(institution.contains("作者单位") && institution.contains("发布机关"));
        assert!(
            ![source, join, institution]
                .iter()
                .any(|hint| hint.contains("私密"))
        );
        let (label, hint) = mapping.orb_description("required-2", None).unwrap();
        assert_eq!(label, "年份 · 此列必填");
        assert!(hint.contains("必须提供"));
    }

    #[test]
    fn caption_changes_and_same_named_rows_cannot_switch_the_kind_of_advice() {
        let form = Form::new(
            "mapping",
            vec![
                Item::pick("source-0", "年份", "", vec![]).with_field(FieldRole::Institution),
                Item::pick("source-1", "年份", "", vec![]),
            ],
        )
        .with_role(FormRole::Mapping);
        assert!(
            form.orb_description("source-0", None)
                .unwrap()
                .1
                .contains("作者单位")
        );
        assert!(
            !form
                .orb_description("source-1", None)
                .unwrap()
                .1
                .contains("发表年")
        );
        let form = Form::new(
            "rule",
            vec![
                Item::line("source", "正则表达式", ""),
                Item::line("target", "改写", "").with_field(FieldRole::Regex),
            ],
        )
        .with_role(FormRole::EditEntry);
        assert!(
            !form
                .orb_description("source", None)
                .unwrap()
                .1
                .contains("文本模式")
        );
        assert!(
            form.orb_description("target", None)
                .unwrap()
                .1
                .contains("留空会删除")
        );

        let form = Form::new(
            "run",
            vec![
                Item::note("参数快照", "私密路径"),
                Item::fact(FieldRole::MemoryEstimate, "参数快照", "1"),
            ],
        )
        .with_role(FormRole::RunDetails);
        for item in &form.fields {
            assert!(super::note_purpose(form.role(), item.field_role).is_none());
        }
    }

    #[test]
    fn run_and_export_help_uses_the_owning_form_and_visible_metadata() {
        let run = Form::new(
            "运行信息",
            vec![Item::fact(FieldRole::Parameters, "快照文件", "私密路径")],
        )
        .with_role(FormRole::RunDetails);
        let (_, info) = run.orb_description(&run.orb_key(0), None).unwrap();
        assert!(info.contains("定位参数文件") && !info.contains("私密"));
        let fields = vec![Item::flag("csv", "独立数据表", true)];
        for role in [FormRole::RunExport, FormRole::HistoryExport] {
            let form = Form::new("改名的导出窗口", fields.clone()).with_role(role);
            let (_, csv) = form.orb_description("csv", None).unwrap();
            assert!(csv.contains("每张数据表单独保存"));
        }
        let unrelated = Form::new("导出本次运行", fields);
        let (_, csv) = unrelated.orb_description("csv", None).unwrap();
        assert!(!csv.contains("每张数据表单独保存"));
        // A custom node can have exactly the same display title and field key.
        let node = Form::new(
            "导出本次运行",
            vec![
                Item::line("_label", "节点名称", ""),
                Item::flag("_enabled", "执行此节点", true),
                Item::flag("csv", "导出", true),
            ],
        )
        .node("example", false, 3, vec![]);
        let (_, csv) = node.orb_description("csv", None).unwrap();
        assert!(!csv.contains("每张数据表单独保存"));
    }

    #[test]
    fn descriptions_use_full_guidance_and_never_copy_drafts_or_options() {
        let hint =
            "第一行填写标题列名，第二行填写摘要列名。\n选好列以后，先用预览核对正文的拼接顺序。";
        let mut form = Form::new(
            "字段映射与正文",
            vec![
                Item::line("body", "正文列", "未提交的私密文字")
                    .multi(98.)
                    .required()
                    .hint(hint),
                Item::pick("method", "方式", "a", vec![("a".into(), "保密列名".into())])
                    .hint("选择匹配方式。")
                    .choice_hint(|v| {
                        if v == "a" {
                            "按列匹配。"
                        } else {
                            "按行匹配。"
                        }
                    }),
                Item::note("第一条", "保密正文"),
                Item::note("第二条", "保密附件"),
            ],
        )
        .with_role(FormRole::Mapping)
        .detail("保密预览");
        let (title, body) = form.orb_description("body", None).unwrap();
        assert_eq!(title, "正文列");
        assert!(body.contains("必填") && body.contains(hint));
        assert!(!body.contains("私密") && !body.contains("保密"));
        let (_, first) = form.orb_description("method", None).unwrap();
        assert!(first.contains("选择匹配方式") && first.contains("按列匹配"));
        assert!(!first.contains("保密"));
        form.fields[1].value = "b".into();
        assert!(
            form.orb_description("method", None)
                .unwrap()
                .1
                .contains("按行匹配")
        );
        for i in 2..=3 {
            let (title, body) = form.orb_description(&form.orb_key(i), None).unwrap();
            assert_eq!(title, form.fields[i].label);
            assert!(!body.contains("保密"));
        }
        assert!(form.orb_description("", None).is_none());
        assert!(form.orb_description("@99", None).is_none());
    }

    #[test]
    fn candidate_search_cannot_explain_the_underlying_form() {
        let form = Form::new(
            "过滤",
            vec![
                Item::checklist("values", "候选词", vec!["私密词".into()], vec![]),
                Item::line("other", "备注", "私密备注"),
            ],
        );
        assert!(form.orb_description("other", Some((0, true))).is_none());
        for multi in [true, false] {
            let (title, body) = form.orb_description("values", Some((0, multi))).unwrap();
            assert!(title.contains("候选词") && title.contains("搜索"));
            assert_eq!(body.contains("Ctrl + Enter"), multi);
            assert!(!body.contains("私密"));
        }
    }

    #[test]
    fn inspection_respects_visibility_and_does_not_change_the_f2_destination() {
        let mut form = Form::new(
            "分词",
            vec![
                Item::line("_label", "节点名称", "未提交"),
                Item::flag("_enabled", "执行此节点", true),
                Item::flag("enable_ngrams", "生成 n-gram", false),
                Item::line("ngram_min", "最少词数", "2"),
            ],
        )
        .node("tokenize", false, 4, vec![]);
        assert!(form.orb_description("_label", None).is_none());
        assert!(form.orb_description("ngram_min", None).is_none());
        assert!(
            form.orb_description("enable_ngrams", None)
                .unwrap()
                .1
                .contains("参数设置")
        );
        let target = form.coach_target(3).unwrap();
        assert_eq!(target.index, 2);
        assert_eq!(form.fields[2].value, "false");
        form.coach_target(0).unwrap();
        assert!(form.orb_description("enable_ngrams", None).is_none());
        assert!(
            form.orb_description("_label", None)
                .unwrap()
                .1
                .contains("节点与连线")
        );
        assert_eq!(form.fields[0].value, "未提交");
    }
}
