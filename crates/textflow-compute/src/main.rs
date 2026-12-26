#![forbid(unsafe_code)]
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};
use std::{
    env,
    io::{self, BufRead, BufWriter, Write},
    path::PathBuf,
};
use textflow_compute::wasm;
use textflow_compute::{Query, RunControl, analyze, exchange, semantic};
type Plugins = BTreeMap<String, Arc<wasm::Plugin>>;
fn bind(query: &mut Query, plugins: &Plugins) -> Result<()> {
    query.options.bind_models()?;
    query.options.bind_plugins(|hash| {
        plugins
            .get(hash)
            .cloned()
            .with_context(|| format!("缺少插件 {hash}，请用 --plugin 指定对应的 .wasm 文件"))
    })
}

const USAGE:&str="TextFlow Compute  ·  原生 Rust 文本统计
  textflow-compute --input <请求.json|request.json.gz|原文.txt|数据.csv|数据.tsv|工作簿.xlsx|工作簿.xls|数据.jsonl> [--output <新文件.json> | --export <新目录>]
  textflow-compute --input <数据文件> --all --export <新目录> [--reports]
  --reports 在 CSV、JSON 之外生成 Excel 工作簿、离线 HTML 报告和 PNG 图表
  --plugin <插件.wasm> 允许本次计算或 --stdio 使用指定的表格插件，可多次指定
  --plugin-info <插件.wasm> 读取节点说明、参数与 SHA-256
  --models 列出模型、版本、大小和安装状态
  --model-install <ID> 显式下载，--model-import <ID> <目录> 离线导入
  --model-verify <ID> 核验本机内容，--model-remove <ID> 移除该模型
  --embed <模型ID> 按文档计算向量，可加 --search <检索文本>
  --vector-cache <目录> 复用该目录的逐篇向量，默认不写缓存
  --threads <1..32> 设置 CPU 工作线程的上限（含 --stdio），优先于 TEXTFLOW_THREADS
  textflow-compute --stdio
  textflow-compute --version
直接启动时读取一份 UTF-8 JSON 请求并把结果写入标准输出。--stdio 每行接受 {\"id\":1,\"query\":{...}}。\n可用 bind_rules 加载一套词表，带 rules_sha256 查询，最后用 clear_rules 释放。";

// Reject explicit null for a supplied dictionary operation. A misspelled
// handle must never be treated as an ordinary request with an empty dictionary.
fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    id: Value,
    #[serde(default, deserialize_with = "present")]
    query: Option<Query>,
    #[serde(default, deserialize_with = "present")]
    bind_rules: Option<std::sync::Arc<[textflow_compute::Rule]>>,
    #[serde(default, deserialize_with = "present")]
    rules_sha256: Option<String>,
    #[serde(default, deserialize_with = "present")]
    clear_rules: Option<bool>,
}
#[derive(Deserialize)]
struct Identifier {
    id: Value,
}

#[derive(serde::Serialize)]
#[serde(untagged)]
enum Response {
    Analysis {
        id: Value,
        result: Box<textflow_compute::Report>,
    },
    Bound {
        id: Value,
        rules_sha256: String,
        rule_count: usize,
    },
    Cleared {
        id: Value,
        cleared: bool,
    },
    Error {
        id: Value,
        error: String,
    },
}

fn dispatch(frame: Frame, rules: &mut Option<textflow_compute::RuleSession>) -> Result<Response> {
    let id = frame.id;
    match (
        frame.query,
        frame.bind_rules,
        frame.rules_sha256,
        frame.clear_rules,
    ) {
        (Some(query), None, None, None) => Ok(Response::Analysis {
            id,
            result: Box::new(analyze(query)?),
        }),
        (None, Some(entries), None, None) => {
            let count = entries.len();
            let session = textflow_compute::RuleSession::new(entries)?;
            let digest = session.dictionary_hash().to_owned();
            *rules = Some(session);
            Ok(Response::Bound {
                id,
                rules_sha256: digest,
                rule_count: count,
            })
        }
        (None, None, None, Some(true)) => {
            *rules = None;
            Ok(Response::Cleared { id, cleared: true })
        }
        (Some(query), None, Some(hash), None) => {
            let active = rules.as_mut().context("当前进程尚未加载词表")?;
            ensure!(
                active.dictionary_hash() == hash,
                "词表摘要与当前进程不一致，请重新加载词表"
            );
            Ok(Response::Analysis {
                id,
                result: Box::new(active.analyze(query)?),
            })
        }
        _ => anyhow::bail!("每行只支持一个 query、bind_rules 或 clear_rules 操作"),
    }
}

fn serve(mut input: impl BufRead, mut out: impl Write, plugins: &Plugins) -> Result<()> {
    let mut rules = None;
    loop {
        let mut line = Vec::new();
        if input.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let response = match serde_json::from_slice::<Frame>(&line) {
            Ok(mut frame) => {
                drop(line);
                let id = frame.id.clone();
                frame
                    .query
                    .as_mut()
                    .map(|query| bind(query, plugins))
                    .transpose()
                    .and_then(|_| dispatch(frame, &mut rules))
                    .unwrap_or_else(|e| Response::Error {
                        id,
                        error: format!("{e:#}"),
                    })
            }
            Err(error) => {
                let id = serde_json::from_slice::<Identifier>(&line)
                    .map(|r| r.id)
                    .unwrap_or_default();
                Response::Error {
                    id,
                    error: error.to_string(),
                }
            }
        };
        serde_json::to_writer(&mut out, &response)?;
        out.write_all(b"\n")?;
        out.flush()?;
    }
    Ok(())
}

fn model_command(flag: &str, mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<()> {
    use semantic::models::{ModelStore, catalog, model};
    let store = ModelStore::new(semantic::models::default_root()?);
    let mut emit = |p: semantic::models::Progress| {
        if p.done == p.total {
            eprintln!("已处理 {} 字节", p.done);
        }
    };
    let result = if flag == "--models" {
        ensure!(args.next().is_none(), "--models 不接收额外参数");
        let inventory = store.inventory()?;
        let entries=catalog().iter().map(|m|serde_json::json!({
            "id":m.id,"name":m.name,"task":m.task,"languages":m.languages,
            "model_sha256":m.fingerprint(),"revision":m.revision,"precision":m.precision,
            "license":m.license,"source":m.url(),"dimensions":m.dimensions,"max_tokens":m.max_tokens,
            "bytes":m.bytes(),"download_bytes":m.download_bytes(),"files":m.downloads(),
            "state":inventory.iter().find(|s|s.id==m.id).map(|s|s.state)
        })).collect::<Vec<_>>();
        serde_json::json!({"directory":store.root(),"models":entries})
    } else {
        let id = args
            .next()
            .and_then(|v| v.into_string().ok())
            .context("请提供模型 ID，可用 --models 查看")?;
        let spec = model(&id)?;
        let offline = if flag == "--model-import" {
            Some(PathBuf::from(args.next().context("请选择模型文件夹")?))
        } else {
            None
        };
        ensure!(args.next().is_none(), "模型管理操作只能单独使用");
        match flag {
            "--model-install" | "--model-import" => {
                store.install(&id, offline.as_deref(), &mut emit, &|| false)?;
            }
            "--model-verify" => {
                store.verify(&id, &mut emit, &|| false)?;
            }
            "--model-remove" => store.remove(&id)?,
            _ => anyhow::bail!("未知模型操作"),
        }
        serde_json::json!({"id":id,"model_sha256":spec.fingerprint(),"status":store.inventory()?.into_iter().find(|s|s.id==id)})
    };
    serde_json::to_writer_pretty(io::stdout().lock(), &result)?;
    println!();
    Ok(())
}

fn run() -> Result<()> {
    if let Some(flag) = env::args_os().nth(1)
        && let Some(
            flag @ ("--models" | "--model-install" | "--model-verify" | "--model-remove"
            | "--model-import"),
        ) = flag.to_str()
    {
        return model_command(flag, env::args_os().skip(2));
    }
    let mut args = env::args_os().skip(1);
    let (mut source, mut output, mut dir) = (None, None, None);
    let mut worker = false;
    let mut all = false;
    let mut reports = false;
    let mut plugins = Plugins::new();
    let (mut embed, mut search, mut vector_cache) = (None, None, None);
    while let Some(arg) = args.next() {
        match arg.to_str().unwrap_or("") {
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--version" => {
                println!("textflow-compute {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--input" => source = Some(PathBuf::from(args.next().context("--input 缺少文件名")?)),
            "--output" => output = Some(PathBuf::from(args.next().context("--output 缺少文件名")?)),
            "--export" => dir = Some(PathBuf::from(args.next().context("--export 缺少目录名")?)),
            "--plugin" | "--plugin-info" => {
                let file = PathBuf::from(args.next().context("请指定 .wasm 文件")?);
                let plugin = wasm::Plugin::compile(&wasm::read(&file)?)?;
                if arg == "--plugin-info" {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(
                            &serde_json::json!({"sha256":plugin.sha256,"manifest":plugin.manifest})
                        )?
                    );
                    return Ok(());
                }
                ensure!(plugins.len() < 32, "一次最多加载 32 个插件");
                plugins.insert(plugin.sha256.clone(), Arc::new(plugin));
            }
            "--threads" => {
                let n = args
                    .next()
                    .and_then(|s| s.to_str()?.parse::<usize>().ok())
                    .context("--threads 后须填写 1 至 32 的整数")?;
                textflow_kernels::runtime::set_cli_threads(n).map_err(anyhow::Error::msg)?;
            }
            "--stdio" => worker = true,
            "--all" => all = true,
            "--reports" => reports = true,
            "--embed" => {
                embed = Some(
                    args.next()
                        .and_then(|v| v.into_string().ok())
                        .context("--embed 需要模型 ID")?,
                )
            }
            "--search" => {
                search = Some(
                    args.next()
                        .and_then(|v| v.into_string().ok())
                        .context("--search 需要检索文本")?,
                )
            }
            "--vector-cache" => {
                vector_cache = Some(PathBuf::from(
                    args.next().context("--vector-cache 缺少目录")?,
                ))
            }
            _ => anyhow::bail!("未知参数 {}\n{USAGE}", arg.to_string_lossy()),
        }
    }
    let stdout = io::stdout();
    let mut stream = BufWriter::with_capacity(128 << 10, stdout.lock());
    if worker {
        ensure!(
            source.is_none()
                && output.is_none()
                && dir.is_none()
                && !all
                && !reports
                && embed.is_none()
                && search.is_none()
                && vector_cache.is_none(),
            "--stdio 只能与 --threads 或 --plugin 同用"
        );
        return serve(io::stdin().lock(), stream, &plugins);
    }
    ensure!(
        output.is_none() || dir.is_none(),
        "--output 和 --export 不可同时使用"
    );
    ensure!(!reports || dir.is_some(), "--reports 需要 --export 目录");
    let mut query = match source {
        Some(file) => exchange::load(&file)?,
        None => exchange::read_request(io::stdin().lock())?,
    };
    if all {
        query.options.enable_all();
    }
    ensure!(
        search.is_none() || embed.is_some(),
        "--search 需要 --embed 指定模型"
    );
    if let Some(id) = embed {
        ensure!(
            !query.options.uses_models(),
            "请求中已指定语义节点，请直接编辑原请求"
        );
        let mut plan = semantic::Plan {
            embedding: Some(semantic::Embedding {
                model: id,
                ..Default::default()
            }),
            ..Default::default()
        };
        if let Some(text) = search {
            plan.analysis.search = true;
            plan.query = text;
        }
        query.options.semantic = Some(Box::new(plan));
    }
    bind(&mut query, &plugins)?;
    let report = if let Some(dir) = vector_cache {
        ensure!(query.options.uses_models(), "--vector-cache 仅用于语义分析");
        let control =
            RunControl::default().with_vector_cache(dir.join("textflow-vectors-v1.sqlite"));
        textflow_compute::analyze_cancellable(query, &control, |_, _| {})?
    } else {
        analyze(query)?
    };
    if let Some(dir) = dir {
        if reports {
            exchange::export_with(&report, &dir, textflow_files::Formats::all())?;
        } else {
            exchange::export(&report, &dir)?;
        }
        serde_json::to_writer(&mut stream, &exchange::summarize(&report))?;
    } else if let Some(path) = output {
        textflow_files::publish_file(&path, |out| {
            serde_json::to_writer(out, &report)?;
            Ok(())
        })?;
        return Ok(());
    } else {
        serde_json::to_writer(&mut stream, &report)?;
    }
    stream.write_all(b"\n")?;
    stream.flush()?;
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e:#}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn explicit_rules_are_isolated_replaced_and_cleared() {
        let mut rules = vec![json!({"source":"the","kind":"stopwords","id":"stop"})];
        for i in 0..1024 {
            rules.push(json!({"source":format!("test{i}"),"kind":"stopwords"}))
        }
        let digest =
            textflow_compute::RuleSession::new(serde_json::from_value(json!(rules)).unwrap())
                .unwrap();
        let hash = digest.dictionary_hash();
        let docs = json!([{"doc_id":"test","raw_text":"the city and the river"}]);
        let query = json!({"documents":docs});
        let inline = json!({"documents":docs,"rules":rules});
        let frames = [
            json!({"id":0,"bind_rules":rules}),
            json!({"id":1,"query":query,"rules_sha256":hash}),
            json!({"id":2,"query":query}),
            json!({"id":3,"query":inline}),
            json!({"id":4,"query":inline,"rules_sha256":hash}),
            json!({"id":5,"query":query,"rules_sha256":null}),
            json!({"id":6,"bind_rules":[{"kind":"stopwords","source":" "}]}),
            json!({"id":7,"query":query,"rules_sha256":hash}),
            json!({"id":8,"bind_rules":[]}),
            json!({"id":9,"query":query,"rules_sha256":hash}),
            json!({"id":10,"bind_rules":rules}),
            json!({"id":11,"clear_rules":true}),
            json!({"id":12,"query":query,"rules_sha256":hash}),
            json!({"id":13,"query":query,"rules_sha":hash}),
            json!({"id":14,"query":query}),
        ];
        let mut input = vec![0xff, b'\n'];
        for v in frames {
            serde_json::to_writer(&mut input, &v).unwrap();
            input.push(b'\n');
        }
        let mut out = vec![];
        serve(input.as_slice(), &mut out, &Plugins::new()).unwrap();
        let mut all = serde_json::Deserializer::from_slice(&out).into_iter::<Value>();
        assert!(all.next().unwrap().unwrap()["error"].is_string());
        let r = all.collect::<Result<Vec<_>, _>>().unwrap();
        for (i, v) in r.iter().enumerate() {
            assert_eq!(v["id"], i);
        }
        assert_eq!(r[0]["rules_sha256"], hash);
        assert_eq!(r[0]["rule_count"], 1025);
        for key in [
            "tables",
            "input_sha256",
            "options",
            "token_count",
            "enabled_rules",
        ] {
            assert_eq!(r[1]["result"][key], r[3]["result"][key], "{key}");
            assert_eq!(r[7]["result"][key], r[3]["result"][key], "{key}");
            assert_eq!(r[2]["result"][key], r[14]["result"][key], "{key}");
        }
        assert_ne!(r[1]["result"]["token_count"], r[2]["result"]["token_count"]);
        assert!(
            r[7]["result"]["batches"]
                .as_array()
                .unwrap()
                .contains(&json!("reused_rule_program"))
        );
        assert_eq!(r[11]["cleared"], true);
        for i in [4, 5, 6, 9, 12, 13] {
            assert!(r[i]["error"].is_string(), "{i}");
        }
    }

    #[test]
    fn invalid_frame_does_not_kill_worker() {
        let input = "oops\n{\"id\":\"bad\",\"query\":{}}\n{\"id\":2,\"query\":{\"documents\":[{\"doc_id\":\"a\",\"raw_text\":\"river river\"}]}}\n";
        let mut out = Vec::new();
        serve(input.as_bytes(), &mut out, &Plugins::new()).unwrap();
        let frames = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str::<Value>(s).unwrap())
            .collect::<Vec<_>>();
        assert!(frames[0]["error"].is_string());
        assert_eq!(frames[1]["id"], "bad");
        assert!(frames[1]["error"].is_string());
        assert_eq!(frames[2]["id"], 2);
        assert_eq!(frames[2]["result"]["tables"]["frequency_table"][0]["tf"], 2);
    }
}
