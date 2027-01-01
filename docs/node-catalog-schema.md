# 原生节点目录与端口契约

目录用于创建节点、解释参数和指导连线。项目保存每个节点实例的配置、位置和端口。[Plan::compile](../crates/textflow-core/src/native/pipeline/plan.rs) 校验连接和执行安排，[工作流预检](../crates/textflow-core/src/native/pipeline/check.rs) 继续核对已知列与参数，运行时按实际数据和资源再检查。单独新增目录行不会注册算子。

想按分析问题选择参数，请参阅[工作流节点怎么调](workflow-parameters.md)。下文说明开发者需要维护的持久化字段、端口和编译约束。

## 定义来自哪里

内置节点由 [register_nodes](../crates/textflow-core/src/native_index.rs) 合成。工作台从资源目录读静态文件，离线检查与参数解释通过 [registry](../crates/textflow-core/src/workflow/connections.rs) 读编入程序的同一份资源，两条路径复用注册函数。变更静态文件后要同时重新编译并检查打包资源。

| 来源 | 数量 | 职责 |
| --- | ---: | --- |
| [resources/native-catalog.json](../resources/native-catalog.json) | 51 | 2 个输入、15 个处理、26 个分析、6 个输出和 2 个编排元素。 |
| [语义参数](../crates/textflow-core/src/semantic_nodes.rs) | 14 | 按 [NODES](../crates/textflow-language/src/config.rs) 定义任务、模型选项与端口。 |
| [文档节点](../crates/textflow-core/src/workflow/documents.rs) | 3 | 按分组回选、提取文档字段、按编号回选。 |
| [视图](../crates/textflow-core/src/views.rs) | 5 | 表输入、词项映射、词云、排行与组合报告。 |
| [对象操作](../crates/textflow-compute/src/frame/object.rs) | 30 | `OPS` 登记研究对象与图形操作，其中 8 个输出 `Figure`。 |
| [表变换](../crates/textflow-compute/src/frame/steps.rs) | 14 | `Step` 提供稳定标识、名称、输入槽位、输出键和列推断方式。 |
| [工作区插件](../crates/textflow-core/src/native/plugins.rs) | 随工作区变化 | 追加已启用且登记过的 Wasm 表格插件。 |

[程序校验的清单](node-audit/current/README.md) 共 117 项内置定义，含 136 个输入、143 个输出和 662 个参数。去除编排用的 `group`、`note` 后有 115 种可执行节点。导入配置 `profiles` 和用户安装的插件单独计数。清单按工作台的 10 个用途分区展示，同一分区可以包含多个来源的节点。

静态目录顶层包含 `schema_version`、`product_version`、`builtin_samples_revision`、`node_definitions`、`port_compatibility`、`profiles` 和 `plugin_errors`。加载时检查模式版本 `1.0`、包版本、非空节点和配置列表。注册时移除旧复核门的 `on_missing` 参数，合并动态定义、标注参数层级并检查类型名非空且唯一。教学模板的 `builtin_samples_revision` 必须与目录匹配。资源位置和工作区初始化见[原生工作流运行时](workflow-runtime.md)。

## 定义、实例和参数

[workflow.rs](../crates/textflow-core/src/workflow.rs) 中 `CatalogEntry.kind` 反序列化自目录的 `type`。`Workflow::add` 将它保存为 `Node.node_type`。例如下方节选自 `save_xlsx`，展示其中两个参数和主要连接信息，省略部分描述与布局字段。

```json
{
  "type": "save_xlsx",
  "title": "保存 XLSX",
  "category": "output",
  "description": "把上游表格结果整理成 Excel 文件。",
  "inputs": [
    {"port_id": "table_in", "port_type": "AnyTable", "label": "表格输入", "allow_multiple": true}
  ],
  "outputs": [
    {"port_id": "artifact", "port_type": "ExportArtifact", "label": "导出产物", "artifact_kind": "export"}
  ],
  "params": [
    {"param_id": "file_prefix", "label": "文件名前缀", "kind": "string", "default_value": "tables"},
    {"param_id": "export_xlsx", "label": "启用 Excel 导出", "kind": "boolean", "default_value": true}
  ],
  "runtime": {"step_id": "export", "executor": "export.save_xlsx", "output_node": true},
  "graph": {"size": {"w": 280, "h": 210}, "toolbox_order": 420},
  "ui": {
    "schema_version": "1.0",
    "layout": [
      {"widget": "text", "config_key": "file_prefix", "label": "文件名前缀"},
      {"widget": "switch", "config_key": "export_xlsx", "label": "启用 Excel 导出"}
    ]
  }
}
```

- `type`、`param_id`、`port_id` 是持久化标识，改显示名时保持这些标识不变。一个图可有同类节点的多个实例。`node_id` 在图内唯一，连线分别保存 `edge_id`、`from_node`、`from_port`、`to_node` 和 `to_port`。
- 新建节点复制输入输出、标题和 `params[*].default_value`，由调用方提供 `position`。`graph.size` 复制到实例的 `size`，`graph.toolbox_order` 用于工具箱排序。默认 `ui_state` 含 `bypassed` 和 `collapsed`。仅折叠卡片不影响执行。
- Studio 通过 [`Workflow::add_for_corpus`](../crates/textflow-core/src/workflow.rs) 新建节点，在[项目默认值](../crates/textflow-core/src/workflow/defaults.rs)中读取预先汇总的来源、机构或年份，给筛选、条件路由、分组比较和关键性分析预填真实值。含逗号的来源按单值存入 `values` 数组。显式恢复默认值时再读取当前项目，打开、复制和运行旧图不会重新推断。
- `runtime.step_id` 与当前 `node_impl_version` 写入实例的 `runtime_meta`。目录的 `executor`、`output_node`、`cacheable` 等是描述性元数据。原生输出节点集合由 `plan::SINKS` 指定，算子调度和复用由 Rust 代码控制。项目提供的执行器字符串不会作为代码运行。
- `Workflow`、`Node`、`Port` 和 `Edge` 通过扁平扩展字段保留未知元数据。保存时应在原图副本上编辑，避免用新目录重新生成历史节点。流程的 `meta.execution_profile` 控制旧图自动执行保护，迁移或另存副本的处理见[旧项目迁移](migration.md)。

### 表单怎样解释参数

[原生参数表单](../apps/native/src/graph/commands.rs)按目录的 `params` 构建控件，`boolean` 用开关，`enum` 使用 `options[*].label` 显示并写回 `value` 的原始类型，`number` 和 `string` 使用文本输入。`ui.layout` 通过 `config_key` 关联提示和约束。`textarea`、以 `_text` 结尾的键或原值为数组的字段可使用多行输入。

`CatalogEntry::value` 和 `Param::parse` 负责解析值。数字按 JSON 数字读取并检查 `min`、`max`，`step = 1` 时要求整数。数组可接受 JSON 数组或拆分后的词项。对象必须仍是 JSON 对象。默认值为空的可选项允许清空。[表单分派](../apps/native/src/graph/commands/fields.rs)与[项目字段](../apps/native/src/graph/commands/project_fields.rs)另行处理语料范围、元数据、词表选择、实体类型及旧版结构化字段。保存时先复制原配置，再更新已知字段。搜索用的文档标题、分表名称和类型显示名不应替换实际编号或代码。

[分析参数绑定](../crates/textflow-compute/src/tuning.rs)由节点类型限定可读字段。给统计、关键词、聚类或网络节点添加参数时，应同时验证默认值、合法范围、实际执行、运行记录与同类节点重复出现时的结果归属。语义选项由[语义编译器](../crates/textflow-core/src/native/pipeline/plan/semantics.rs)单独处理。例如四个任务的图配置都叫 `min_confidence`，同一次分析请求里分别写入任务各自的阈值。旧图缺少新增字段时使用兼容默认值，默认值不额外写进计算请求。

实验的 `node_overrides` 同样按内置目录验证键和值。语义节点使用同一套定义，例如向量粒度 `unit` 可为 `document`、`paragraph` 或 `sentence`。Wasm 参数需要合并继承值，再用已登记的插件清单校验。

## 连线规则

工作台通过 [Workflow::connection_route](../crates/textflow-core/src/workflow/connections.rs) 检查启用状态、端口角色和已有连线，决定能否直连、复用现有切词节点或补入新切词节点。保存的图需要包含已经确认的实际路径。

`Workflow::connect` 查找两端实例及端口，通过 `Compatibility::can_link` 检查类型，再拒绝成环和重复的连线。输入端口未明确声明 `allow_multiple = true` 时，只能有一条入边。导入旧图后仍需进行编译预检，端口类型通过只是第一步。

| 端口 | 连接要求 |
| --- | --- |
| 同类型普通端口 | 来源和目标的 `port_type` 相同。 |
| 语料层级 | 依 `port_compatibility.corpus_order` 比较下标，来源下标小于或等于目标下标时允许连接。具体算子仍须满足所需的上游语义。 |
| `AnyTable`、`AnyRenderable`、`AnyAnalysisResult` | 分别检查 `table_sources`、`renderable_sources` 和 `analysis_result_sources`。为保留旧图的图表连接，`can_link` 也允许部分已知表端口接入 `AnyRenderable`。 |
| `SemanticInput` | 仅接收 `TokenCorpus` 或 `FilteredTokenCorpus`。 |
| `ViewRows` 与研究对象 | 可接入同类型、`AnyTable` 和 `AnyAnalysisResult`。`Figure`、`TermFigure` 和 `ReportLayout` 可额外接入 `AnyRenderable`。 |
| `FigureInput` | 组合报告的输入可连接多张 `Figure` 或 `TermFigure`。 |
| 语义输出 | `SemanticTable`、`SemanticVectors`、`SemanticSearch` 均可接入以上三类通用结果端口。 |

端口编号与结果键有时不同。例如 `keyword_table` 对应 `keyword_result`，`feature_term_table` 对应 `selected_feature_terms`。映射见 [workflow::key](../crates/textflow-core/src/workflow/wiring.rs)。同类分析有多个实例时，`textflow_compute::result_key` 会生成 `frequency_table`、`frequency_table__2` 等独立键。结果追溯应同时读取实际连接、节点编号和运行记录中的输出绑定。

### 表变换的执行、列与实例

以“按键回选”为例，`select_keys` 消费 `left_table_in` 上要保留的原行和 `right_table_in` 上的键集合。两条线的创建顺序可以颠倒。左键 `field` 从槽 0 选列，右键 `right_field` 从槽 1 选列。输出 `matched_rows` 的列沿用左表，命中行的 `Origin(0, i)` 和 `Origin(1, j)` 分别指向两份直接输入的物理行。右表重复键不会放大结果。第二个实例使用 `matched_rows__2`，查看证据时还需核对运行、节点编号和实际输入表。

- [Compute 表变换](../crates/textflow-compute/src/frame/steps.rs) 在 `steps!` 中声明 14 个成员。同一声明生成枚举、按节点名和结果基名查找、固定顺序和兼容的 `STEPS` 元组列表。`Inputs::Single` 使用 `table_in`，`Inputs::Pair` 使用有序左右端口。`Step::apply` 选择算法，[Schema::derive](../crates/textflow-compute/src/frame/meaning.rs) 逐项决定列的度量是否仍然成立。图里的 `join_results` 由控制流单独编译，带可选顶点表的网络图由对象契约负责。
- [Core 表单](../crates/textflow-core/src/views/frame.rs) 在同一字段声明旁给出默认值、选择哪一路的列、是否多选、层级和显示条件。[工作台](../apps/native/src/graph/commands.rs) 用 `column_picker` 选择控件，[参数解释](../crates/textflow-core/src/native/pipeline/binding/parameters.rs) 和精灵按相同的层级与依赖说明哪些字段生效。输出列名和含改名语法的表达式保持文本输入。
- [编辑器列建议](../crates/textflow-core/src/views/schema.rs) 和[执行预检](../crates/textflow-core/src/native/pipeline/check/columns.rs) 均调用 `Step::header`。建议模式允许尚未配置完成的保列节点展示已知字段。预检模式仍检查字段名称和参数。透视后的列名由真实取值决定，因此预检不把已知分组列当成完整结果。均值和中位数填补在预检时只要求输入列存在，执行时再检查有效观测。真实空表不能凭空产生填充值。
- [执行](../crates/textflow-core/src/native/pipeline/views/evaluation.rs) 按输入槽读取上游，调用 `frame::transform`，保存实际列、输入表、逐行来源和审计数据。[实例绑定](../crates/textflow-core/src/native/pipeline/plan/schedule.rs) 负责结果键。[检查点](../crates/textflow-core/src/native/pipeline/views/checkpoints.rs) 只复用符合条件的已核验结果。

### 条柱图误差范围

“分组条柱图”只有在“分组并排”、不换算占比、同一位置不合并时才接受原始观测的上下界。编辑一对已有的上下界后，若切换到堆积、换算占比或汇总并应用修改，工作台会清空刚失效的两项映射。撤销可恢复上一次编辑。仅更改图名不清空映射。打开历史图不改写配置，直接请求传入冲突的上下界、只传入一个端点或引用不存在的列时仍报错。执行检查、字段显示与编辑使用同一个 [BarBounds 策略](../crates/textflow-compute/src/frame/object/visual.rs)。

### 新增一个表变换

1. 先约定持久化的 `kind`、`out`、端口、参数名、旧图缺字段时的行为以及空表和错误示例。在 `steps!` 追加一行，保持旧标识和已有顺序。选定列策略，在 `Step::apply` 与 `Schema::step_measures` 完成穷尽匹配。算法检查资源限制和取消，记录直接输入的行来源。
2. 在 `views/frame.rs` 中按枚举成员声明字段。检查哪些字段读上游，哪些字段创建新列。需要用户选择的口径要保留明确的未选状态。在[卡片目录](../apps/native/src/graph/catalog.rs) 使用枚举成员添加图标、用途、示例和搜索词，标题和节点标识从契约读取。精灵使用正常目录与工作台控件。
3. 并行开发时先让一人提交共享契约和可编译的入口，再分别实现算法与单测、Core 表单与工作流验收、Studio 卡片与交互验证。每个共享文件同一时间只由一人修改。合入时复核变更后的实际目录、连接与历史绑定。新增图形操作走 `OPS`、[绘图参数](../crates/textflow-core/src/views/plots.rs)、[图形计算](../crates/textflow-compute/src/frame/object/visual.rs) 和[场景](../crates/textflow-files/src/charts/figure/scene.rs)，另查导出和来源。
4. 为[逐项计算测试](../crates/textflow-compute/src/frame/steps/tests.rs) 和[工作流契约测试](../crates/textflow-core/tests/table_contract.rs) 增加独立期望。测试应覆盖真实目录创建、空表、错误字段、左右接线、重复实例、重新打开项目和归档来源。下面的清单校验按已提交的基线比较，运行时保持 `TEXTFLOW_REFRESH_NODE_AUDIT` 未设置。若产品有意新增或修改定义，先检查差异，再按[清单维护说明](node-audit/current/README.md) 单独更新。

```powershell
cargo test --locked -p textflow-compute --lib frame::
cargo test --locked -p textflow-core --test table_contract --test composition
cargo test --locked -p textflow-studio --features capture -- graph::commands::tests graph::catalog:: forms::node::tests --nocapture
cargo xtask lint
cargo xtask test-desktop
cargo xtask test-workflows
```

原生交互和打包后图表回放使用[开发验证说明](development.md)中的独立工作区、两档窗口和 `--figures-only`。参数选择器的位置或交互有变时另跑 `--pickers-only`。

## 14 个语义节点怎样连接

| 输入端口 | 节点类型 |
| --- | --- |
| `token_corpus_in`，类型 `SemanticInput` | `semantic_embedding`、`semantic_sentiment`、`semantic_ner`、`semantic_zero_shot`、`semantic_stance` |
| `embedding_in`，类型 `SemanticVectors` | `semantic_neighbors`、`semantic_duplicates`、`semantic_search`、`semantic_clusters`、`semantic_projection`、`semantic_topics`、`semantic_keywords`、`semantic_research` |
| `search_in`，类型 `SemanticSearch` | `semantic_rerank` |

例如将 `tokenize.token_corpus` 接入文本向量，向量端口 `semantic_embedding` 接入语义检索，检索端口 `semantic_search` 接入重排，再将重排结果接到 `save_xlsx.table_in`。需要筛选后词项时，第一条边改用 `filter_terms.filtered_token_corpus`。编译器会再次检查端口标识、类型和生产者。

输出列表由 [analysis_outputs](../crates/textflow-compute/src/passes.rs) 定义。主题节点会生成 `semantic_topics` 和 `semantic_topic_terms` 两张表，研究节点有九张独立结果表。各表的 `result_bundle_key` 与 `port_id` 对应，可单独接入输出节点。模型下载与图编辑分开，缺少权重时仍能创建和检查图。

## Wasm 与扩展测试

`wasm-plugins/index.json` 位于本机工作区。已启用模块以 `wasm_<sha256>` 作为节点类型，接收 `table_in`，输出 `wasm_table`，两端类型都是 `AnyTable`。执行前按摘要核对已登记模块。导入项目不会自动安装插件。如果项目引用的模块缺失，应提示用户核对清单与摘要。详见 [Wasm 插件](wasm.md)。

新增原生节点需要同时检查目录、参数解释、端口生产者、编译分支、计算实现、结果绑定和历史导出。修改标识时增加旧项目往返测试，覆盖未识别的扩展字段、重复节点、错误端口和无效参数。`cargo test --locked -p textflow-core` 检查核心逻辑，`cargo xtask test-workflows` 运行包含实际教学图、迁移与插件的集成测试。
