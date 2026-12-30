# 原生节点目录与端口契约

目录用于创建节点、解释参数和指导连线。项目保存每个节点实例的配置、位置和端口。图能否执行由实际的 [Plan::compile](../crates/textflow-core/src/native/pipeline/plan.rs) 判定，新增目录行不会自动注册一个算子。

想按分析问题选择参数，请参阅[工作流节点怎么调](workflow-parameters.md)。下文说明开发者需要维护的持久化字段、端口和编译约束。

## 定义来自哪里

| 来源 | 数量 | 加入时机 |
| --- | ---: | --- |
| [resources/native-catalog.json](../resources/native-catalog.json) | 49 | `native_index::catalog` 读取静态定义，含 2 个输入、15 个处理、26 个分析、4 个输出和 2 个编排元素。 |
| [semantic_nodes.rs](../crates/textflow-core/src/semantic_nodes.rs) | 14 | 在同一个目录函数中按 [NODES](../crates/textflow-language/src/config.rs) 生成语义参数、端口和布局。可选模型列表取自本机支持的模型清单。 |
| [native/plugins.rs](../crates/textflow-core/src/native/plugins.rs) | 随工作区变化 | 在工作区投影和 `GetNodeCatalog` 时追加已启用的 Wasm 表格插件。禁用插件仍可在登记表中查看。 |

未安装插件时，Studio 有 **63 项定义、61 种可执行节点**。`group` 和 `note` 仅用于编排。7 份导入配置在 `profiles`，不计入节点数。`native_samples` 中覆盖传统节点的连线图有 49 项、47 个执行记录。14 个语义节点另由 `semantic_workflow` 的预设和编译测试覆盖。

静态目录顶层包含 `schema_version`、`product_version`、`builtin_samples_revision`、`node_definitions`、`port_compatibility`、`profiles` 和 `plugin_errors`。读取时检查模式版本 `1.0`、当前包版本、非空节点和配置列表，合并语义定义后检查类型名非空且唯一。首次创建工作区时，教学模板的 `builtin_samples_revision` 必须与目录匹配。资源位置和工作区初始化见[原生工作流运行时](workflow-runtime.md)。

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

`Workflow::connect` 查找两端实例及端口，通过 `Compatibility::can_link` 检查类型，再拒绝成环和重复的连线。输入端口未明确声明 `allow_multiple = true` 时，只能有一条入边。导入旧图后仍需进行编译预检，端口类型通过只是第一步。

| 目标输入 | 允许的来源 |
| --- | --- |
| 同类型普通端口 | 来源和目标的 `port_type` 相同。 |
| 语料层级 | 依 `port_compatibility.corpus_order` 比较下标，来源下标小于或等于目标下标时允许连接。具体算子仍须满足所需的上游语义。 |
| `AnyTable`、`AnyRenderable`、`AnyAnalysisResult` | 分别检查 `table_sources`、`renderable_sources` 和 `analysis_result_sources`。为保留旧图的图表连接，`can_link` 也允许部分已知表端口接入 `AnyRenderable`。 |
| `SemanticInput` | 仅接收 `TokenCorpus` 或 `FilteredTokenCorpus`。 |
| 语义输出 | `SemanticTable`、`SemanticVectors`、`SemanticSearch` 均可接入以上三类通用结果端口。 |

端口编号与结果键有时不同。例如 `keyword_table` 对应 `keyword_result`，`feature_term_table` 对应 `selected_feature_terms`。映射见 `plan::key`。同类分析有多个实例时，`textflow_compute::result_key` 会生成 `frequency_table`、`frequency_table__2` 等独立键。结果追溯应同时读取实际连接、节点编号和运行记录中的输出绑定。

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
