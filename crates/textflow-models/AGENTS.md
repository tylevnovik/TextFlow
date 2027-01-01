# 模型目录与存储

- `src/catalog.json` 是本地模型清单。`src/catalog.rs` 在 Windows x64 另读 `acceleration.json`。`Model::fingerprint` 使用序列化的模型描述，字段、顺序、分词器或文件版本变化都要复查 Language 缓存、Neural 握手及既有结果解释。
- `src/location.rs` 决定使用哪个库，`src/store.rs` 的 `ModelStore` 负责来源、安装、校验、发布和移除。`load_verified_matching` 按本轮需要读取校验过的字节。内置目录只读，测试安装和移除使用隔离的用户库。避免根据同名目录或一次盘点结果跳过内容校验。推理载入通过 `verified_bytes` 分段读入最终缓冲区，核对实际长度、文件尾和 SHA-256 后才交付。修改它或安装路径的 `transfer` 时，复测截短、追加、篡改、进度和取消。
- 目录和校验可用 `cargo test --locked -p textflow-models` 单独修改验证。变更模型文件与 [Dist](../../tools/native-dist/AGENTS.md) 共同核对体积、来源、许可和空用户库运行。权重不进 Git。变更推理输入或精度另跑 [Infer](../textflow-infer/AGENTS.md) 实模测试。

## 开工前核对

区分只读随包模型和带安装记录的用户库。目录或指纹变化要联查 Dist、Language 和 Infer，使用隔离库验包。
