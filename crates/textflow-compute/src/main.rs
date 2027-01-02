#![forbid(unsafe_code)]
mod frames;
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
use textflow_compute::{Query, RunControl, analyze_cancellable, exchange, resources, semantic};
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
  --speech 输入.txt 输出.wav [语速倍数] [lvdou|kokoro_female|kokoro_male|kokoro_maple|kokoro_sol|kokoro_michael|kokoro_fenrir|kokoro_v1_<音色>] [--backend cpu|specialized_gpu]  离线合成中文或英语 WAV
  Kokoro 1.0 使用原始音色名，例如 kokoro_v1_am_michael、kokoro_v1_bf_emma。Kokoro 可选 --backend specialized_gpu 启用 Vulkan GPU 声码器。
  --models 列出模型、版本、大小、状态、是否内置和实际路径
  --model-install <ID> 显式下载，--model-import <ID> <目录> 离线导入
  --model-verify <ID> 核验本机内容，--model-remove <ID> 移除用户安装的副本
  --embed <模型ID> 按文档计算向量，可加 --search <检索文本>
  --backend <引擎> 与 --embed 同用，默认 rten，可选 rten_parallel、specialized、specialized_q8、specialized_gpu、ort（另装 ort-cpu-x64）
  specialized_gpu 使用 Windows x64 上的 Vulkan 驱动，自动选择 FP16 协作矩阵或 FP32 分块
  specialized_q8 把 BGE Small 和 MiniLM 的 FP32 编码器临时量化为 INT8，可能改变结果
  --vector-cache <目录> 按模型、引擎和输入复用向量，默认不写缓存
  --threads <1..32> 设置 CPU 工作线程的上限（含 --stdio），优先于 TEXTFLOW_THREADS
  --resources 输出当前系统与本进程的 CPU、内存和可用预算
  --estimate 读取输入后仅预估内存，输出运行建议，不推理或写入结果
  --memory-reserve-mib <正整数> 设置本次系统可用内存预留量，优先于 TEXTFLOW_MEMORY_RESERVE_MIB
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

fn dispatch(
    frame: Frame,
    rules: &mut Option<textflow_compute::RuleSession>,
    control: &RunControl,
) -> Result<Response> {
    let id = frame.id;
    match (
        frame.query,
        frame.bind_rules,
        frame.rules_sha256,
        frame.clear_rules,
    ) {
        (Some(query), None, None, None) => Ok(Response::Analysis {
            id,
            result: Box::new(analyze_cancellable(query, control, |_, _| {})?),
        }),
        (None, Some(entries), None, None) => {
            let count = entries.len();
            let session = textflow_compute::RuleSession::new(entries)?;
            let digest = session.dictionary_hash().to_owned();
            control.check_memory_now()?;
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
                result: Box::new(active.analyze_cancellable(query, control, |_, _| {})?),
            })
        }
        _ => anyhow::bail!("每行只支持一个 query、bind_rules 或 clear_rules 操作"),
    }
}

fn serve(
    mut input: impl BufRead,
    mut out: impl Write,
    plugins: &Plugins,
    control: &RunControl,
) -> Result<()> {
    let mut rules = None;
    while let Some(request) = frames::read(&mut input, control)? {
        let response = match request {
            Ok(mut frame) => {
                let id = frame.id.clone();
                frame
                    .query
                    .as_mut()
                    .map(|query| bind(query, plugins))
                    .transpose()
                    .and_then(|_| dispatch(frame, &mut rules, control))
                    .unwrap_or_else(|e| Response::Error {
                        id,
                        error: format!("{e:#}"),
                    })
            }
            Err(error) => error,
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
        let entries = catalog()
            .iter()
            .map(|m| {
                let status = inventory.iter().find(|s| s.id == m.id).context("缺少模型状态")?;
                Ok(serde_json::json!({
                    "id":m.id,"name":m.name,"task":m.task,"languages":m.languages,
                    "model_sha256":m.fingerprint(),"revision":m.revision,"precision":m.precision,
                    "license":m.license,"source":m.url(),"dimensions":m.dimensions,"max_tokens":m.max_tokens,
                    "bytes":m.bytes(),"download_bytes":m.download_bytes(),"files":m.downloads(),
                    "state":status.state,"bundled":status.bundled,"path":status.path
                }))
            })
            .collect::<Result<Vec<_>>>()?;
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
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--speech")) {
        let mut args = env::args_os().skip(2);
        let input = PathBuf::from(args.next().context("请提供 UTF-8 文本文件")?);
        let path = PathBuf::from(args.next().context("请提供 WAV 输出路径")?);
        let mut positional = Vec::new();
        let mut speech_backend = textflow_compute::speech::SpeechBackend::Cpu;
        let mut backend_set = false;
        while let Some(arg) = args.next() {
            if arg == "--backend" {
                ensure!(!backend_set, "--backend 不可重复指定");
                let v = args
                    .next()
                    .and_then(|s| s.into_string().ok())
                    .context("--backend 缺少计算设备名称")?;
                speech_backend = textflow_compute::speech::parse_backend(&v)?;
                backend_set = true;
            } else {
                positional.push(arg);
            }
        }
        ensure!(
            positional.len() <= 2
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("wav")),
            "用法 --speech 输入.txt 输出.wav [语速倍数] [音色] [--backend cpu|specialized_gpu]"
        );
        let speed = positional
            .first()
            .map(|s| s.to_string_lossy().parse::<f64>())
            .transpose()?
            .unwrap_or(1.);
        let voice = textflow_compute::speech::parse_voice(
            positional
                .get(1)
                .map(|s| s.as_os_str())
                .unwrap_or(std::ffi::OsStr::new("lvdou"))
                .to_str()
                .context("无效音色名称")?,
        )?;
        use std::io::Read;
        let mut text = String::new();
        std::fs::File::open(input)?
            .take(65537)
            .read_to_string(&mut text)?;
        let data = textflow_compute::speech::save_voice_with_backend(
            text,
            speed,
            voice,
            speech_backend,
            &path,
            &RunControl::default(),
        )?;
        println!("{data}");
        return Ok(());
    }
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
    let mut status = false;
    let mut estimate = false;
    let mut memory_reserve = None;
    let mut all = false;
    let mut reports = false;
    let mut plugins = Plugins::new();
    let (mut embed, mut search, mut vector_cache) = (None, None, None);
    let mut backend = None;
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
            "--resources" => status = true,
            "--estimate" => estimate = true,
            "--memory-reserve-mib" => {
                ensure!(
                    memory_reserve.is_none(),
                    "--memory-reserve-mib 不可重复指定"
                );
                let value = args.next().context("--memory-reserve-mib 后请填写正整数")?;
                memory_reserve = Some(resources::parse_mib(&value.to_string_lossy())?);
            }
            "--all" => all = true,
            "--reports" => reports = true,
            "--embed" => {
                embed = Some(
                    args.next()
                        .and_then(|v| v.into_string().ok())
                        .context("--embed 需要模型 ID")?,
                )
            }
            "--backend" => {
                ensure!(backend.is_none(), "--backend 不可重复指定");
                let value = args
                    .next()
                    .and_then(|v| v.into_string().ok())
                    .context("请指定有效的推理引擎，使用 --help 查看")?;
                backend = Some(semantic::Backend::requested(&value).map_err(anyhow::Error::msg)?);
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
    let mut control = RunControl::default().with_memory_reserve_mib(memory_reserve);
    if worker || status {
        ensure!(
            !(status && worker)
                && (!status || plugins.is_empty())
                && !estimate
                && source.is_none()
                && output.is_none()
                && dir.is_none()
                && !all
                && !reports
                && embed.is_none()
                && backend.is_none()
                && search.is_none()
                && vector_cache.is_none(),
            "--stdio 或 --resources 不能与输入、预估或导出选项一起使用"
        );
        if status {
            let mut sampler = resources::Sampler::default();
            sampler.sample();
            // sysinfo on macOS first discovers the process, then establishes
            // the task-time baseline. Only the third frame has a CPU delta.
            #[cfg(target_os = "macos")]
            {
                std::thread::sleep(std::time::Duration::from_millis(350));
                sampler.sample();
            }
            std::thread::sleep(std::time::Duration::from_millis(350));
            let sample = sampler.sample();
            let budget = resources::Budget::from_sample(sample.memory, memory_reserve)?;
            serde_json::to_writer(
                &mut stream,
                &serde_json::json!({"sample":sample,"budget":budget}),
            )?;
            stream.write_all(b"\n")?;
            return stream.flush().map_err(Into::into);
        }
        return serve(io::stdin().lock(), stream, &plugins, &control);
    }
    ensure!(
        !estimate || (output.is_none() && dir.is_none() && !reports && vector_cache.is_none()),
        "--estimate 仅打印预估，请移除输出、导出及缓存选项"
    );
    ensure!(
        output.is_none() || dir.is_none(),
        "--output 和 --export 不可同时使用"
    );
    ensure!(!reports || dir.is_some(), "--reports 需要 --export 目录");
    ensure!(
        backend.is_none() || embed.is_some(),
        "--backend 需要 --embed，JSON 请求请设置语义方案中的 backend 字段"
    );
    let selected = control.memory_budget()?;
    // Permit a dry run to explain a blocked target, without making small
    // custom reserves more restrictive than the real run.
    let budget = if estimate {
        preview_budget(selected)
    } else {
        selected
    };
    if let Some(path) = &source
        && let Ok(meta) = path.metadata()
    {
        let len = meta.len();
        resources::check_read(budget, len, "输入文件")?;
        // CLI readers materialize the complete typed request, in contrast
        // with Studio's incremental import into SQLite.
        let cost = match path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "xlsx" => {
                let expanded = textflow_files::xlsx_expanded_bytes(std::fs::File::open(path)?)?;
                len.max(expanded).saturating_mul(4)
            }
            // The inflater is metered on its decoded output, across all members.
            "gz" => len,
            "json" | "xls" => len.saturating_mul(6),
            "csv" | "tsv" | "jsonl" => len.saturating_mul(4),
            _ => len.saturating_mul(2),
        };
        resources::check_read(budget, cost, "解析输入文件")?;
    }
    let mut query = match source {
        Some(file) => exchange::load_with_budget(&file, budget)?,
        None => exchange::read_request_with_budget(io::stdin().lock(), budget)?,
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
            backend: backend.unwrap_or_default(),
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
    if estimate {
        textflow_compute::validate_query(&query)?;
        let decision = control.admission(&query)?;
        let mut json = serde_json::to_value(&decision)?;
        json["summary"] = decision.summary().into();
        json["advice"] = decision.advice().into();
        serde_json::to_writer(&mut stream, &json)?;
        stream.write_all(b"\n")?;
        return stream.flush().map_err(Into::into);
    }
    if let Some(dir) = vector_cache {
        ensure!(query.options.uses_models(), "--vector-cache 仅用于语义分析");
        control = control.with_vector_cache(dir.join("textflow-vectors-v1.sqlite"));
    }
    let report = analyze_cancellable(query, &control, |_, _| {})?;
    if let Some(dir) = dir {
        let formats = if reports {
            textflow_files::Formats::all()
        } else {
            textflow_files::Formats::csv()
        };
        exchange::export_cancellable(&report, &dir, formats, &control)?;
        serde_json::to_writer(&mut stream, &exchange::summarize(&report))?;
    } else if let Some(path) = output {
        return exchange::export_json_cancellable(&report, &path, &control);
    } else {
        serde_json::to_writer(&mut stream, &report)?;
    }
    stream.write_all(b"\n")?;
    stream.flush()?;
    Ok(())
}

fn preview_budget(requested: resources::Budget) -> resources::Budget {
    let auto = resources::Budget::system(requested.memory);
    if requested.reserve_bytes > auto.reserve_bytes {
        auto
    } else {
        requested
    }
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
    fn preview_read_respects_a_lower_custom_reserve_and_can_explain_a_block() {
        use resources::{Budget, MIB, Memory};
        let m = Some(Memory {
            total_bytes: 32 << 30,
            available_bytes: 3 << 30,
        });
        let custom = |n| Budget::from_sample(m, Some(n)).unwrap();
        let small = preview_budget(custom(1024));
        assert_eq!(small.usable_bytes, Some(2048 * MIB));
        assert_eq!(preview_budget(custom(12288)).reserve_bytes, 4096 * MIB);
    }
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
        serve(
            input.as_slice(),
            &mut out,
            &Plugins::new(),
            &RunControl::default(),
        )
        .unwrap();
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
        serve(
            input.as_bytes(),
            &mut out,
            &Plugins::new(),
            &RunControl::default(),
        )
        .unwrap();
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
