# 在原生版使用正则规则

打开“词表中心”，在正则规则下选一张可编辑分表，填写匹配模式和替换目标。启用分表、词条和工作流中规范化步骤的正则选项。也可以将规则作为 Compute 请求的 `regex_rules` 词条。原生版直接在 Rust 中执行这些规则。

## 从一条规则开始

以下是界面里直接输入的文本。反斜杠只写一次。

| 目的 | 匹配模式 | 替换目标 | 输入 | 规范化结果 |
| --- | --- | --- | --- | --- |
| 只改编号和“号”之间的数字 | `(?<=编号)(\d+)(?=号)` | `id_\1` | 编号123号 其他32号 | 编号 id_123 号 其他32号 |
| 排除特定前后缀 | `(?<!pre)fix(?!ing)` | `target` | fix prefix fixing | target prefix fixing |
| 调换两段 | `(?P<code>[a-z]+)-(?P<n>\d+)` | `\g<n>_\g<code>` | ab-12 | 12_ab |
| 合并紧邻的重复词 | `\b(?P<w>\w+)\s+(?P=w)\b` | `\g<w>` | test test | test |
| 在完整匹配前面加标记 | `x\d+` | `tag_\g<0>` | x7 x8 | tag_x7 tag_x8 |

运行时按列表顺序在清洗后的正文中替换。清洗中的大小写转换、标点处理和宽度转换会影响匹配。每次替换前后自动加空格，规范化结束时合并空白并去掉首尾空白。目标留空可移除匹配内容，用空格分开两侧。词表中的“命中”与节点预览可以用来核对结果。原始词序或词形还可能被下游的分词、词典与过滤改变。

## 用独立引擎核对

保存以下 UTF-8 JSON 为 `rules.json`。JSON 字符串内的反斜杠需要写成两个。

```json
{
  "documents": [{"doc_id":"D1","raw_text":"编号123号 编号7号 其他32号"}],
  "options": {
    "apply_regex_rules":true, "first_match":true, "audit":true, "preview_stages":true
  },
  "rules": [
    {"kind":"regex_rules","source":"(?<=编号)(\\d+)(?=号)","target":"id_\\1","id":"number"},
    {"kind":"regex_rules","source":"id_(\\d+)","target":"code_\\1","id":"label"}
  ]
}
```

运行 `.\textflow-compute.exe --input rules.json`。检查 `stage_previews[0].normalized_text`，应为“编号 id_123 号 编号 id_7 号 其他32号”。`tables.audit_table` 中规则 `number` 的 `occurrences` 为 2。`target_term` 保留原始替换模板，可以用 `rule_entry_id` 追到词条。首条命中模式会处理**这条规则在该文档中的全部匹配**，随后跳过余下的正则规则。把 `first_match` 设成 `false` 让后续规则继续处理，两个编号都会变成 `code_` 开头。

## 可用写法与边界

- 模式支持常见正负前瞻 `(?=…)`、`(?!…)`，固定宽度正负后顾 `(?<=…)`、`(?<!…)`，编号反向引用 `\1` 和 Python 命名反向引用 `(?P=name)`。`\Z` 表示绝对结尾，`$` 也可匹配最后一个换行符之前的位置。
- 替换目标支持 `\1` 到 `\99`、`\g<编号>`、`\g<名称>`。省略的可选组替换为空串。`\g<1>0` 是第 1 组后加数字 0，`\10` 会查找第 10 组。`\\` 表示反斜杠，`\n` 和 `\t` 会在最后的空白合并步骤折成空格。`$1` 按字面保留。
- 原生规则区分大小写，去重时也保留 `\d` 与 `\D` 的区别。旧版 Python 词表可能在合并分表时按大小写折叠去重。逐篇替换和次数的对照以相同的启用词条为前提。需要复核历史结果时请对比规则编号、输入预览和审计表。
- 使用普通模式时优先使用 Rust `regex`。环视和模式内组引用等交给 [fancy-regex 0.22](https://docs.rs/fancy-regex/0.22.0/fancy_regex/struct.RegexBuilder.html)。仅支持 [Python 3.12 的常见规则与替换形式](https://docs.python.org/3.12/library/re.html#re.sub)。字符类集合运算、部分 Unicode 字符的词边界与大小写折叠、复杂内联选项可能和旧版不同。避免依赖可变宽度后顾、递归调用或其他引擎的特殊指令。错误的捕获组引用会报错，即使当前文档没有命中。
- 模式和目标各最多 64 KiB。需要扩展匹配的转换后模式最多 8 KiB，扩展程序最多 16,384 条指令，单次虚拟机查找的回溯上限是 250,000。每条规则每篇最多 100 万次匹配，所有正则处理过程中单篇文本最多比处理前增加 8 MiB。超出限制会中止运行并报告错误。可通过缩短重复范围、加入明确边界或拆分规则降低开销。

[命令行与请求](compute.md) · [工作流引擎](native-engine.md) · [规则对照测试](../crates/textflow-compute/tests/regex.rs)
