# 验证笔记与可执行最小探针

[实验结果](validation.md) · [用例定义](graph-cases.csv) · [期望输出](cases.csv)

下方代码在 0.4.6 的独立源码副本上重新编译并跑完。用项目锁定的 Rust、原 Cargo.lock 和当前版本资源。只在临时源码副本把本页 Rust 代码块存为 crates/textflow-core/examples/audit_replay.rs。传入两个参数，第一项必须是不存在的工作目录，第二项指向本报告的 graph-cases.csv。用未装插件的独立环境。在副本根目录执行下列 PowerShell，源码副本需含原始中文路径和资源。

```powershell
$env:TEXTFLOW_NATIVE_RESOURCES = (Resolve-Path -LiteralPath ./resources).Path
$isolated = Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
cargo run --locked -p textflow-core --example audit_replay -- $isolated ./docs/node-audit/graph-cases.csv
```

**读数**　前两行应为默认路由 716 直连、190 分词桥，改成表路由 768 直连、152 分词桥。can_link 为 1,009，编辑器两种模式取并集为 986。两个不同节点实例间穷举 85×70 个输出与输入，包括同类型的两个实例。两层取并集 1,059。没有遍历所有历史端口、既有连线、旁路和插件。两实例测试不含第三个已存在的分词节点，不能推断 ViaTokenizer 不受支持。

**图复核**　两批分别初始加载独立项目。按 CSV 中出现顺序创建节点和原始边，此处刻意绕过界面构图验证来测存档编译防线。implicit、focus-frequency、mode-contradiction 等是负例，不代表编辑器允许画出错误线。所有提交前先检查，9 条 CHECK 预期拒绝，一条 one-join 在 RUN 时拒绝，33 条 OK。same-no-save 不保存，隔离重复保存因素。本次又在未加观测字段的副本里用这个探针验证了 43 个状态，成功案例的各表行数全部与原始账本一致，关键连接与机构主题全表摘要复核一致。脚本不写入已有项目，不使用任何用户路径。保存的配置和边足以复核语义，重建的边编号和时间戳不保证一致。

**全表指纹**　按本次 run_id 从新工作区的 project.db 的 artifacts 读取 node_id、row_count、payload_json_gz，以 gzip 解压并解析 JSON。对象递归按键排序、保留数组原顺序、UTF-8 无 ASCII 转义、紧凑分隔后求 SHA256。可检查同一实例的完整表对照。数字按本次 Python JSON 解码再编码的表示，仅用于这份证据，不作为生产系统的规范摘要标准。

**其余复核**　49 项连通图来自 [catalog_connected_graph](../../crates/textflow-core/tests/native_samples.rs#L169)，语义基线另建语料→分词→过滤→向量，挂八种向量消费者、检索下接重排，过滤支路另接四个分类/实体节点，查询填“检测”，命题填“支持”。[参数 CSV](parameters.csv) 给出试改值和检查结果，按 [check.rs](../../crates/textflow-core/src/native/pipeline/check.rs#L70) 中 Plan 编译成功后只读序列化 options，逐键比较，实验覆盖仅展示生效链的一个切面。完整回放与原始研究数据抽样方式见[验证记录](validation.md)。

## Rust 重放代码

```rust
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{collections::HashSet, env, path::PathBuf};
use textflow_core::{
    engine::{Action::*, Config, Session},
    inspect_workflow,
    workflow::{Edge, Workflow},
};

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().collect();
    ensure!(args.len() == 3, "需要空目录路径和 graph-cases.csv");
    let dir = PathBuf::from(&args[1]);
    std::fs::create_dir(&dir)?;
    let mut s = Session::new(Config::for_workspace(dir.join("catalog"))?);
    let w = s
        .execute(LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .unwrap();
    let mut low = 0;
    let mut both = HashSet::new();
    for mode in [false, true] {
        let (mut direct, mut bridge) = (0, 0);
        for left in &w.node_definitions {
            for right in &w.node_definitions {
                let mut g = Workflow::default();
                let l = g.add(left, Default::default());
                let r = g.add(right, Default::default());
                for node in &mut g.nodes {
                    if mode && node.node_type == "conditional_router" {
                        node.config["source_kind"] = "table_field".into();
                    }
                }
                let u = g.node(&l).unwrap();
                let v = g.node(&r).unwrap();
                for p in &u.outputs {
                    for q in &v.inputs {
                        low += usize::from(!mode && w.port_compatibility.can_link(p, q));
                        if let Ok(route) = g.connection_route(&w, u, p, v, q) {
                            both.insert((
                                &left.kind,
                                p.port_id.clone(),
                                &right.kind,
                                q.port_id.clone(),
                            ));
                            if route == textflow_core::workflow::ConnectionRoute::Direct {
                                direct += 1
                            } else {
                                bridge += 1
                            }
                        }
                    }
                }
            }
        }
        println!("table={mode} direct={direct} bridge={bridge}");
    }
    println!("can_link={low} editor_union={}", both.len());
    let rows = csv::Reader::from_path(&args[2])?
        .records()
        .collect::<Result<Vec<_>, _>>()?;
    for batch in ["bench", "extra"] {
        let mut db = Session::new(Config::for_workspace(dir.join(batch))?);
        let ws = db
            .execute(LoadWorkspace, &json!({}), |_| {})?
            .workspace
            .unwrap();
        let id = &ws
            .recent_projects
            .iter()
            .find(|p| p.id == "project-open-papers-01")
            .context("缺少论文参考项目")?
            .id;
        let ws = db
            .execute(OpenProject, &json!({"project_id":id}), |_| {})?
            .workspace
            .unwrap();
        let p = ws.current_project.as_ref().unwrap();
        for group in rows.chunk_by(|a, b| a[0] == b[0]) {
            if &group[0][1] != batch {
                continue;
            }
            let name = &group[0][0];
            let mut g = p.workflow().unwrap().clone();
            g.nodes.clear();
            g.edges.clear();
            for row in group {
                let id = g.add(
                    ws.definition(&row[3]).context("缺节点")?,
                    Default::default(),
                );
                let n = g.node_mut(&id).unwrap();
                n.node_id = row[2].to_owned();
                n.config = serde_json::from_str(&row[4])?;
                let pos: Value = serde_json::from_str(&row[5])?;
                n.position = serde_json::from_value(pos[0].clone())?;
                n.ui_state = pos[1].clone();
                for edge in row[6].split(" / ").filter(|x| !x.is_empty()) {
                    let (source, input) = edge.split_once('→').context("缺输入")?;
                    let (parent, output) = source.split_once('.').context("缺输出")?;
                    g.edges.push(Edge {
                        edge_id: format!("e{}", g.edges.len()),
                        from_node: parent.into(),
                        from_port: output.into(),
                        to_node: row[2].into(),
                        to_port: input.into(),
                        extra: Default::default(),
                    });
                }
            }
            if let Err(e) = inspect_workflow(&g) {
                println!("{name} CHECK {}", e.message);
                continue;
            }
            if matches!(
                name,
                "implicit"
                    | "focus-frequency"
                    | "repeat-join"
                    | "mode-contradiction"
                    | "two-source"
                    | "kw-as-feature"
                    | "topic-as-cluster"
                    | "semantic-evaluate"
                    | "cross-graph"
            ) {
                println!("{name} UNEXPECTED ACCEPT");
                continue;
            }
            if name != "same-no-save" {
                db.execute(SaveProject, &p.workflow_patch(&g), |_| {})?;
            }
            match db.execute(
                RunWorkflow,
                &json!({"project_id":id,"run_mode":"incremental","execution_mode":"auto"}),
                |_| {},
            ) {
                Ok(x) => {
                    let project = x.workspace.unwrap().current_project.unwrap();
                    let r = project.latest().unwrap();
                    let counts: Vec<_> = project
                        .result_counts
                        .iter()
                        .filter(|(_, v)| **v > 0)
                        .collect();
                    println!(
                        "{name} OK {counts:?} reuse={}",
                        r["execution_plan"]["result_reuse_source"].is_string()
                    );
                }
                Err(e) => println!("{name} RUN {e:#}"),
            }
        }
    }
    Ok(())
}
```
