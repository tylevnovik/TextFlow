# 产品 workspace 直接依赖

由 `cargo xtask architecture --write` 读取 Cargo 元数据生成。`cargo xtask lint` 检查依赖方向、图与渲染器版本。

箭头从调用方指向直接依赖。合并统计所有目标、特性和依赖类别。外部包、独立工具、进程通信与数据流见[架构地图](../architecture.md)。

```mermaid
flowchart LR
  compute["textflow-compute"]
  compute --> files
  compute --> kernels
  compute --> language
  compute --> wasm
  core["textflow-core"]
  core --> compute
  core --> files
  core --> kernels
  core --> models
  dist["textflow-dist"]
  dist --> models
  files["textflow-files"]
  infer["textflow-infer"]
  infer --> models
  infer --> neural
  kernels["textflow-kernels"]
  language["textflow-language"]
  language --> models
  language --> neural
  language --> semantic
  models["textflow-models"]
  neural["textflow-neural"]
  semantic["textflow-semantic"]
  studio["textflow-studio"]
  studio --> core
  studio --> models
  wasm["textflow-wasm"]
```

|成员清单|直接依赖的本地成员|
|---|---|
|[textflow-compute](../../crates/textflow-compute/Cargo.toml)|files、kernels、language、wasm|
|[textflow-core](../../crates/textflow-core/Cargo.toml)|compute、files、kernels、models|
|[textflow-dist](../../tools/native-dist/Cargo.toml)|models|
|[textflow-files](../../crates/textflow-files/Cargo.toml)|无|
|[textflow-infer](../../crates/textflow-infer/Cargo.toml)|models、neural|
|[textflow-kernels](../../crates/textflow-kernels/Cargo.toml)|无|
|[textflow-language](../../crates/textflow-language/Cargo.toml)|models、neural、semantic|
|[textflow-models](../../crates/textflow-models/Cargo.toml)|无|
|[textflow-neural](../../crates/textflow-neural/Cargo.toml)|无|
|[textflow-semantic](../../crates/textflow-semantic/Cargo.toml)|无|
|[textflow-studio](../../apps/native/Cargo.toml)|core、models|
|[textflow-wasm](../../crates/textflow-wasm/Cargo.toml)|无|
