# 表变换节点族：默认值、层级、禁用条件与参数生效核对

[工作台内置节点实表](README.md) · [TF-005 核对范围](#范围与方法) · [实现依据](../parameters.md)

## 范围与方法

下一批最近改动的节点族取 14 个表变换（`select_columns`、`convert_column`、`fill_missing`、`filter_rows`、`sort_rows`、`unique_rows`、`derive_column`、`standardize_values`、`aggregate_rows`、`append_rows`、`pivot_rows`、`unpivot_rows`、`select_keys`、`term_set`）。近期提交 `1d76889`、`bf8dbb2`、`6a7bf3f`、`2bdb370` 把这些节点族的字段、层级、显示条件和输出声明集中到 `views/frame.rs` 与 `steps!`。

- 声明来源：`crates/textflow-core/src/views/frame.rs`、`crates/textflow-compute/src/frame/steps.rs`、`crates/textflow-core/src/workflow/tiers.rs`。
- 内核：`crates/textflow-compute/src/frame.rs`、`derive.rs`、`aggregate.rs`、`combine.rs`、`standardize.rs`。
- 同一组输入：`id,tf,text,lo\na,2,alpha,1\nb,6,beta,3\nc,4,,4\nd,2,gamma,5`；另测同列空表。
- 编辑器：Studio 真实目录条目经 `graph::commands::fields::items` 构建控件，再用 `forms::node` 的 `Form` 层级与显示条件取每个控件的 active/visible；同一配置交给 `inspect_workflow` 对照执行计划的参数绑定 active/层级/禁用条件/未启用显示，以及输入、输出与结果键。
- 内核与完整工作流：对每个受条件禁用的参数单独改值，比较内核输出的列、行、来源与审计 JSON（空表重复），并保存/重开项目、运行完整工作流比较结果表行和计划绑定；另验证每个条件的启用侧仍显示并确实改变结果。

## 声明与禁用条件

全部 14 个节点共 51 个参数，除 `convert_column.invalid`、`sort_rows.keep_ties`、`derive_column.invalid` 为高级外，其余为基础组。每个节点只有一个输出端口，类型 `ViewRows`，`result_bundle_key` 等于声明输出键（第二个实例使用 `__2` 后缀）；单输入节点端口 `table_in`，双输入节点 `left_table_in`、`right_table_in`，输入类型均为 `AnyTable`。

| 节点 | 参数（默认值，层级） | 条件禁用规则 | 输出键 |
|---|---|---|---|
| `select_columns` | columns（""，基础） | 无 | selected_rows |
| `convert_column` | field（""）、data_type（number）、new_field（""）、invalid（error，高级） | 无 | converted_rows |
| `fill_missing` | field（""）、missing_mode（flag）、new_field（缺失）、replacement（0）、data_type（number） | new_field 仅缺失标记；replacement 与 data_type 仅按指定值填入 | filled_rows |
| `filter_rows` | field（""）、operator（eq）、values_text（""） | values_text 仅在 operator 不是缺值/有值判断时启用 | filtered_rows |
| `sort_rows` | field（""）、direction（desc）、order_type（numeric）、limit（0）、keep_ties（true，高级） | 无 | sorted_rows |
| `unique_rows` | keys（""）、keep（first） | 无 | unique_rows |
| `derive_column` | field（""）、calculation（add）、other_field（""）、constant（""）、concat_separator（""）、new_field（计算值）、invalid（error，高级） | other_field 与 constant 仅在加减乘除/占比/拼接时启用；constant 另要求 other_field 为空；concat_separator 仅拼接时启用 | derived_rows |
| `standardize_values` | value_field（""）、group_by（""）、scale_method（ask）、scale_missing（error）、new_field（scaled） | 无 | standardized_rows |
| `aggregate_rows` | group_by（""）、value_field（""）、aggregation（count）、new_field（汇总值） | value_field 仅在非行数汇总时启用 | grouped_rows |
| `append_rows` | align（strict）、source_field（""） | 无 | appended_rows |
| `pivot_rows` | group_by（""）、pivot_field（""）、value_field（""）、aggregation（count） | value_field 仅在非行数汇总时启用 | pivoted_rows |
| `unpivot_rows` | columns（""）、name_field（指标）、value_field（数值）、drop_missing（false） | 无 | unpivoted_rows |
| `select_keys` | field（""）、right_field（""）、membership（include） | 无 | matched_rows |
| `term_set` | field（""）、case_sensitive（true） | 无 | term_set_rows |

`parameter_state` 对这些字段返回 `Requires(…)` / `NeedsInput(…)` 时，编辑器隐藏控件，执行计划绑定的对应参数 active=false、value=“不参与”、source=“未启用”并带禁用条件。默认空语料添加值由目录默认值直接复制；表变换不读取项目语料自动预填。

## 核对结果

| 检查 | 覆盖 | 结果 |
|---|---|---|
| 目录声明与输出 | 14 节点/51 参数逐项对照默认值、层级、默认条件；14 个输出端口、输入端口、标题、结果键 | 通过 |
| 编辑器与执行计划 | 14 个默认状态（51 个控件键、值和层级）；15 个条件状态（5 个有条件节点，覆盖缺失模式、缺值/有值判断、四种单列计算、带右列加减、拼接、行数/数值汇总、透视）逐参数对照 active/可见/层级 | 通过 |
| 禁用参数内核 | 15 个触发状态共 31 个禁用参数逐项改值（包括类型不合法值、超长分隔符、不存在的列），比较列、行、来源与审计 JSON；可执行空表的状态重复 | 31/31 输出不变 |
| 禁用参数完整工作流 | 11 个触发状态 19 个禁用参数逐项改值，保存并完整运行，比较结果表行、输入/输出绑定与全部参数 active；重开项目 | 19/19 结果与绑定不变 |
| 启用侧反例 | 8 个启用参数改值，确认状态仍为显示且输出改变 | 8/8 生效 |
| 已修正遗漏 | 原 `aggregate_rows` / `pivot_rows` 在行数聚合时审计仍回显配置的 `value_field`，使禁用参数改变审计 JSON/运行详情（结果行不变）。已让审计只记录实际参与计算的字段，非行数汇总行为不变 | 修正后 31 项审计也逐字节一致 |

命令（基线 `679bbc0` 认领，测试时主树已含同批其他提交）：

```powershell
cargo test --locked -p textflow-core --test table_contract
cargo test --locked -p textflow-compute --lib frame::
cargo test --locked -p textflow-studio --features capture graph::commands::tests::table_transform_editor_matches_plan_active_tiers_defaults_and_values
```

## 观察与未测

- 计划的 `configuration` 指纹和参数绑定的 `requested` 字段按设计保留原始节点配置；修改禁用参数会改变该指纹和 requested，但 `active` 为 false，`value`/结果输出不变。本次没有把它当作结果，也没有删除这层缓存身份。
- 未覆盖：其余 102 个内置节点族、插件/Wasm 参数、语义节点继承规则；未重跑 GPUI 控件布局回放（本次为真实目录条目与表单逻辑单测，不是像素截图）；未测历史旧图缺失新字段时的逐项迁移。
