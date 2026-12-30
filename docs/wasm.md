# 用 Rust 和 WebAssembly 扩展工作流

## 试用词频占比

1. 在 Studio 的“设置”中找到“表格插件”，点“查看随包示例”。也可以点“安装插件”选择 `term-share.wasm` 或其他本地模块。在确认页检查名称、版本、来源和 SHA-256，再点“安装并启用”。
2. 打开一个有语料、词频统计和 CSV 导出节点的项目。在工作流点“添加节点”，在“扩展”里选“词频占比”，点“添加到画布”。选中“词频统计”，用连接命令把“词频表”接到“词频占比”的“输入表”。再把“插件结果”接到 CSV 导出的表格输入。可同时保留原来的词频表导出。
3. 双击插件节点调整“最低词频”和“显示词频”，按 F5 保存并运行。在“分析结果”中选中“词频占比”。例如“河”出现 3 次，“桥”出现 1 次，最低词频为 2 时只显示“河”，占比仍为 75%。计算分母包括筛选前表中的全部词频。
4. 在“设置”里停用插件后，历史结果仍可查阅。再次运行依赖它的流程前请重新启用。若更换机器，请安装校验值相同的文件。原文件损坏时可以从可信副本重新安装。

一个模块提供一个表格节点。每个节点接收一张表，返回一张可查看、可继续连接的表。多个实例可以使用不同参数。每个流程最多 32 个 Wasm 节点。在对照实验里可以给同一个插件的参数设置多组取值。内置耗时较长的文本处理和模型仍由 Rust 引擎直接执行。

## 在独立 Compute 复算

在发行包目录打开 PowerShell，使用 UTF-8 的终端执行以下示例。运行已保存的 `request.json.gz` 时，同样通过 `--plugin` 明确提供原文件。一个进程可以重复传入这个选项。`--stdio` 模式在启动时载入模块，后续帧只传数据。

```powershell
$module = '.\term-share.wasm'
$info = .\textflow-compute.exe --plugin-info $module | ConvertFrom-Json
$info.manifest
$query = @{
  stage = 'filtered'
  documents = @(@{doc_id = 'a'; filtered_tokens = @('河','桥','河','河')})
  options = @{table_steps = @(@{
    inputs = @{table_in = 'frequency_table'}
    action = @{step = 'wasm_table'; config = @{
      sha256 = $info.sha256
      ordinal = 1
      label = '词频占比'
      params = @{min_tf = 2; show_count = $true}
    }}
  })}
} | ConvertTo-Json -Depth 12
$file = Join-Path $env:TEMP ("tf-" + [guid]::NewGuid().ToString('N') + ".json")
[IO.File]::WriteAllText($file, $query, [Text.UTF8Encoding]::new($false))
.\textflow-compute.exe --plugin $module --input $file
```

`tables.wasm_table` 包含 `term`、`tf` 和 `share_percent`。第 2 个实例使用 `wasm_table__2`。`ordinal` 在同一请求内不能重复。每次运行记录模块编号、版本、完整 SHA-256、输入表、输出表和生效参数。缺少模块、内容不一致或参数错误会中断本次运行。

## 编写插件

参考 [Rust SDK](../plugins/rust/sdk/src/lib.rs) 和[示例工程](../plugins/rust/term-share/src/lib.rs)。SDK 是独立的 Cargo 工作区。用 Rust 编写自己的表格函数时，在 `[lib]` 中设置 `crate-type = ["cdylib"]` 并依赖 `textflow-plugin`。下面的例子保留有词项的行。

```rust
use textflow_plugin::{Value, json, table_plugin};

table_plugin!(json!({
    "id":"local.keep-terms", "name":"保留词项", "version":"1.0.0",
    "description":"仅保留 term 列非空的行"
}), keep);

fn keep(rows: &[Value], _: &Value) -> textflow_plugin::Result {
    Ok(rows.iter()
        .filter(|row| row["term"].as_str().is_some_and(|s| !s.trim().is_empty()))
        .cloned().collect())
}
```

在仓库根目录编译随包示例，仅开发者需要 Rust 工具链。

```powershell
cargo test --locked --manifest-path plugins/rust/Cargo.toml --target-dir target/plugin-sdk
cargo build --locked --manifest-path plugins/rust/Cargo.toml --target-dir target/plugin-sdk --release --target wasm32-unknown-unknown -p term-share
```

生成的插件位于 `target/plugin-sdk/wasm32-unknown-unknown/release/term_share.wasm`。宿主按文件内容识别模块，更改或重新编译后可能产生新校验值。请保留旧文件以便复算旧流程。

## 表格接口 v1 和限制

- 模块不允许导入外部函数、WASI 或宿主内存。仅向插件提供输入表与参数。模块必须导出 `memory`、`textflow_manifest_v1() -> i64`、`textflow_alloc(len: i32) -> i32` 和 `textflow_run() -> i64`。两个 i64 返回值的高 32 位是字节偏移，低 32 位是字节数。整数作为无符号位模式解释。
- 清单为 UTF-8 JSON，必填 `id`、`name`、`version`，可选 `description`、`params` 和 `schema`。每个参数需要 `key`、`label`、`kind` 和 `default`。最多 16 个参数，类型为 `number`、`text` 或 `bool`。编号和参数键以 ASCII 字母开始，允许 ASCII 字母、数字、点、下划线或短横线，最长 64 字节。文本参数最多 4,096 字节。
- 宿主调用分配函数后写入 UTF-8 JSON `{"config":{},"rows":[]}`，再调用运行函数。输出应为扁平对象数组或 `{"error":"说明"}`。可返回空数组。行中必须有列名，列名不能重复，列值限数字、文本、布尔值和空值。
- 模块最大 4 MiB，清单最大 32 KiB。输入和输出各不超过 8 MiB、10 万行。输出至多 128 个不同列名、50 万个单元格。桌面端在当前项目会话中最多复用 3 个不超过 1 MiB 的已编译模块，每次复用前仍检查启用状态和文件校验值。每次执行创建独立实例，线性内存上限 64 MiB。初始化和读取说明共享 400 万个计量单位，分配输入与执行共享 2 亿个计量单位。达到计算或内存限制时，可先筛选、汇总或缩小表格。
- 插件安装目录为本机工作区下的 `wasm-plugins`。项目文件保存工作流引用、参数、列说明和结果，宿主不从项目中的路径或附件自动加载代码。校验值用于固定版本，无法证明作者身份。插件能看到连入的表，请仅安装可信来源的文件。

## 可选的表结构声明

当输出字段固定时，在 SDK 提供的 JSON 清单中增加 `schema`。模块入口和数据传输仍使用 v1。下列清单要求输入已有词项和整数词频，输出是两列，分值可以为空。

```json
{
  "id":"example.scores", "name":"词项打分", "version":"1",
  "schema":{
    "input":[{"key":"term","kind":"text","role":"term"},
             {"key":"tf","kind":"integer","role":"count","unit":"次"}],
    "output":[{"key":"term","kind":"text","role":"term"},
              {"key":"score","kind":"number","role":"score","nullable":true}],
    "deterministic":true
  }
}
```

- 输入声明为必需列的子集，其余列会一同传入。省略 `input` 允许接入任意列。输出必须列全，按清单顺序显示，返回空数组仍保留表头。若列数随参数改变，省略整个 `schema`，继续从实际输出识别列名。随包的词频占比插件使用这种方式。
- 每侧最多声明 128 个列名。列名最长 160 字节，可选单位最长 64 字节，均不能只有空白或包含控制字符。同侧列名不可重复。列类型有 `text`、`integer`、`number`、`bool`，整数按 JSON 整数字面量校验。宿主不会把文本数字转成数值，导入的文本列需要先转换类型。`nullable` 默认关闭，打开后接受显式 `null`，每行仍须包含该键。
- 可选角色中，`term` 要求文本，`count` 要求非负整数，`year` 要求整数，`weight` 和 `score` 要求数值或整数。`id`、`document_id`、`source`、`target` 和 `group` 接受文本或整数。`label` 和 `value` 可使用任意一种列类型。
- 在插件详情或节点检查器查看说明。预检按本机已启用的清单检查已知表头。执行按实际模块和每一行检查输入输出。项目内列提示只供编辑。角色和单位没有自动转换效果，`deterministic` 是作者对相同输入、参数能否复现的说明，不能授予执行许可或跳过验证。

## 从 Python 节点迁移

旧 `.py` 插件和动态编译钩子不能执行。迁移工具会保留可识别的节点与连线供核对，不会运行或自动翻译插件代码。

1. 在项目副本中确认旧节点的输入表、列名、参数与输出。若内置节点已覆盖所需功能，优先用它替换旧节点。
2. 若计算只依赖一张表与参数，可参照上面的 Rust SDK 示例改写并编译为 Wasm。跨表计算可先用内置节点连接表格。依赖磁盘或网络的部分需移出插件，在导入前准备好输入数据。
3. 安装并启用新模块，在副本里重新连接输入与下游节点。用相同输入对照已保存的旧结果，检查行数、列名、顺序、空值和舍入。
