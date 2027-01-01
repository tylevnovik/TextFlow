use super::*;
use crate::{Backend, Context, Document, Plan, analyze};
use anyhow::Context as _;
use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, Instant},
};

/// 串行化使用默认全局热槽的单元测试，避免测试之间相互驱逐。
static GLOBAL_POOL_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn registrations_are_released_independently_even_on_pid_reuse() {
    let pid = u32::MAX;
    let first = Registration::new(pid);
    let second = Registration::new(pid);
    assert_eq!(
        active_worker_pids().iter().filter(|&&p| p == pid).count(),
        1
    );
    drop(first);
    assert!(active_worker_pids().contains(&pid));
    drop(second);
    assert!(!active_worker_pids().contains(&pid));
}

#[test]
fn broken_replies_have_distinct_errors() {
    let mut buffer = Vec::new();
    for (input, reason) in [
        ("", "提前结束"),
        ("{}", "缺少帧结束符"),
        ("oops\n", "无法解析"),
    ] {
        let err = read_reply(&mut input.as_bytes(), &mut buffer).unwrap_err();
        assert!(err.to_string().contains(reason), "{err:?}");
    }
}

#[test]
fn handshake_rejects_silent_backend_changes() {
    assert!(Backend::Rten.accepts("rten/0.28.0"));
    assert!(Backend::Ort.accepts(textflow_neural::ORT_ENGINE));
    assert!(!Backend::Ort.accepts("directml/1.15.4+ort/1.24.4"));
    assert!(!Backend::Ort.accepts("ort/1.24.4"));
    assert!(!Backend::Rten.accepts("rten/"));
}

#[test]
fn protocol_two_request_bytes_keep_the_existing_shapes_and_single_lf() -> Result<()> {
    let batch = || Batch {
        items: vec![Input {
            text: "a\nb".into(),
            ..Default::default()
        }],
    };
    let plain = r#"{"items":[{"text":"a\nb","pair":null,"query":false}]}"#;
    let group = format!(r#"{{"batches":[{plain},{plain}]}}"#);
    let vectors = format!(r#"{{"vectors":{{"batches":[{plain}]}}}}"#);
    for (n, format, expected) in [
        (1, ReplyFormat::Predictions, plain),
        (2, ReplyFormat::Predictions, &group),
        (1, ReplyFormat::Vectors { dimensions: 512 }, &vectors),
    ] {
        let request = Request::for_group(
            BatchGroup {
                batches: vec![batch(); n],
            },
            format,
        );
        let wire = encode_request(&request)?.unwrap();
        assert_eq!(wire, format!("{expected}\n").as_bytes());
        let parsed = serde_json::from_slice::<Request>(&wire)?;
        assert!(parsed.validate(true, true).is_ok());
        assert_eq!(parsed.into_group().batches.len(), n);
    }
    Ok(())
}

#[test]
fn escaping_can_overflow_a_group_without_overflowing_its_logical_batches() -> Result<()> {
    let batch = Batch {
        items: vec![
            Input {
                text: "\0".repeat(256 * 1024),
                ..Default::default()
            };
            6
        ],
    };
    let request = Request::for_group(
        BatchGroup {
            batches: vec![batch; 2],
        },
        ReplyFormat::Vectors { dimensions: 512 },
    );
    assert!(encode_request(&request)?.is_none());
    for batch in request.into_group().batches {
        assert_eq!(batch.items.len(), 6);
        assert!(encode_request(&Request::Single(batch))?.is_some());
    }
    Ok(())
}

#[test]
fn interrupted_or_malformed_exchange_drops_its_registered_child() -> Result<()> {
    // Keep a dedicated child alive via a pipe while the test controls replies.
    // No model, installed worker, process-global env mutation or shell required.
    const WAIT: &str = "TEXTFLOW_TEST_WAIT_INFERENCE";
    if std::env::var_os(WAIT).is_some() {
        io::copy(&mut io::stdin().lock(), &mut io::sink())?;
        return Ok(());
    }
    for cancel in [false, true] {
        let child = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "runtime::tests::interrupted_or_malformed_exchange_drops_its_registered_child",
            ])
            .env(WAIT, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        let pid = child.id();
        let (input, pending) = mpsc::sync_channel(1);
        let (tx, output) = mpsc::sync_channel(1);
        let mut local = Local::new(1, Backend::Rten);
        local.worker = Some(Worker {
            child,
            _registration: Registration::new(pid),
            group_format: ReplyFormat::Predictions,
            gpu_profile: None,
            engine: "rten/0.28.0".into(),
            model_bytes: 0,
            input,
            output,
        });
        assert!(active_worker_pids().contains(&pid));
        if !cancel {
            tx.send(Ok(Reply::Ready {
                protocol: 2,
                engine: "rten/0.28.0".into(),
                fingerprint: "a".repeat(64),
            }))
            .unwrap();
        }
        let polls = AtomicUsize::new(0);
        let result = local.request(b"{}\n".to_vec(), 1, ReplyFormat::Predictions, &|| {
            if cancel && polls.fetch_add(1, Ordering::SeqCst) >= 2 {
                bail!("cancelled");
            }
            Ok(())
        });
        assert_eq!(pending.try_recv().unwrap(), b"{}\n");
        let error = result.unwrap_err().to_string();
        assert!(
            error.contains(if cancel { "cancelled" } else { "回复格式" }),
            "{error}"
        );
        assert!(local.worker.is_none());
        assert!(!active_worker_pids().contains(&pid));
    }
    Ok(())
}

static MOCK_WORKER_BIN: Mutex<Option<PathBuf>> = Mutex::new(None);

fn mock_worker_binary() -> Result<PathBuf> {
    let mut slot = MOCK_WORKER_BIN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(path) = slot.as_ref() {
        return Ok(path.clone());
    }
    let dir = std::env::temp_dir().join(format!("textflow-tf014-mock-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let src = dir.join("mock_worker.rs");
    let exe = dir.join(if cfg!(windows) {
        "mock_worker.exe"
    } else {
        "mock_worker"
    });
    fs::write(
        &src,
        r#"
use std::io::{self, BufRead, Write};

fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        out.push(T[b0 >> 2] as char);
        out.push(T[((b0 & 3) << 4) | (b1 >> 4)] as char);
        out.push(if chunk.len() > 1 { T[((b1 & 15) << 2) | (b2 >> 6)] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[b2 & 63] as char } else { '=' });
    }
    out
}

fn parse_texts(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let needle = "\"text\":\"";
    let mut rest = line;
    while let Some(pos) = rest.find(needle) {
        rest = &rest[pos + needle.len()..];
        let mut s = String::new();
        let mut chars = rest.chars();
        let mut consumed = 0;
        let mut esc = false;
        for ch in chars.by_ref() {
            consumed += ch.len_utf8();
            if esc {
                s.push(ch);
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                break;
            } else {
                s.push(ch);
            }
        }
        out.push(s);
        rest = &rest[consumed..];
    }
    out
}

fn main() {
    let counter_path = std::env::var_os("TF_MOCK_COUNTER").expect("counter");
    let pid_log = std::env::var_os("TF_MOCK_PID_LOG").expect("pid log");
    let mode = std::env::var("TF_MOCK_MODE").unwrap_or_else(|_| "normal".into());
    let engine = std::env::var("TF_MOCK_ENGINE").unwrap_or_else(|_| "rten/0.28.0".into());
    let fingerprint = std::env::var("TF_MOCK_FINGERPRINT").expect("fingerprint");
    let dims: usize = std::env::var("TF_MOCK_DIMS").unwrap_or_else(|_| "512".into()).parse().unwrap();
    let defer_gpu = std::env::var_os("TF_MOCK_GPU").is_some();
    let profile = std::env::var("TF_MOCK_GPU_PROFILE").unwrap_or_else(|_| "aa11-bb22".into());
    let delay_ms: u64 = std::env::var("TF_MOCK_DELAY_MS").unwrap_or_else(|_| "0".into()).parse().unwrap();
    let hs_delay_ms: u64 = std::env::var("TF_MOCK_HANDSHAKE_DELAY_MS").unwrap_or_else(|_| "0".into()).parse().unwrap();

    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&pid_log).unwrap();
    writeln!(f, "{}", std::process::id()).unwrap();
    drop(f);
    let spawn_index = std::fs::read_to_string(&counter_path)
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0)
        + 1;
    std::fs::write(&counter_path, spawn_index.to_string()).unwrap();

    if hs_delay_ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(hs_delay_ms));
    }

    let actual_engine = if mode == "drift_engine_on_respawn" && spawn_index >= 2 {
        format!("{engine}+changed")
    } else {
        engine
    };
    let actual_profile = if mode == "drift_gpu_profile_on_respawn" && spawn_index >= 2 {
        "cc33-dd44".to_owned()
    } else {
        profile
    };

    let mut out = io::stdout().lock();
    if defer_gpu {
        writeln!(
            out,
            "{{\"event\":\"gpu_ready\",\"protocol\":2,\"engine\":\"{actual_engine}\",\"fingerprint\":\"{fingerprint}\",\"profile\":\"{actual_profile}\"}}"
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "{{\"event\":\"ready\",\"protocol\":2,\"engine\":\"{actual_engine}\",\"fingerprint\":\"{fingerprint}\"}}"
        )
        .unwrap();
    }
    out.flush().unwrap();

    let mut stdin = io::stdin().lock();
    let mut line = String::new();
    let mut req_idx = 0usize;
    let mut saved = String::new();
    loop {
        line.clear();
        if !saved.is_empty() {
            std::mem::swap(&mut line,&mut saved);
        } else {
            if stdin.read_line(&mut line).unwrap() == 0 {
                break;
            }
            // Force the sender to submit the second request before any reply.
            if mode == "require_pair" && stdin.read_line(&mut saved).unwrap() == 0 {
                break;
            }
        }
        req_idx += 1;
        if delay_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        }
        if (mode == "crash_on_second_req" && spawn_index == 1 && req_idx == 2)
            || (mode == "crash_on_second_req_always" && req_idx == 2)
            || (mode == "drift_engine_on_respawn" && spawn_index == 1 && req_idx == 2)
            || (mode == "drift_gpu_profile_on_respawn" && spawn_index == 1 && req_idx == 2)
        {
            std::process::exit(17);
        }
        if mode == "error_on_second_req" && req_idx == 2 {
            writeln!(out, "{{\"event\":\"error\",\"message\":\"simulated worker error\"}}").unwrap();
            out.flush().unwrap();
            continue;
        }
        if mode == "malformed_on_second_req" && req_idx == 2 {
            out.write_all(b"not-json\n").unwrap();
            out.flush().unwrap();
            continue;
        }
        let compact = line.trim_start().starts_with("{\"vectors\"");
        let texts = parse_texts(&line);
        if compact {
            let mut raw = Vec::with_capacity(texts.len() * dims * 4);
            let mut meta = Vec::with_capacity(texts.len());
            for t in &texts {
                let mut v = vec![0.0f32; dims];
                v[usize::from(t.contains('水') && dims > 1)] = 1.0;
                for x in v {
                    raw.extend_from_slice(&x.to_le_bytes());
                }
                let tokens = t.chars().count().max(1) + 2;
                meta.push(format!("{{\"tokens\":{tokens},\"truncated\":false}}"));
            }
            writeln!(
                out,
                "{{\"event\":\"vectors\",\"dimensions\":{dims},\"rows\":[{}],\"values\":\"{}\"}}",
                meta.join(","),
                b64(&raw)
            )
            .unwrap();
        } else {
            let mut rows = Vec::with_capacity(texts.len());
            for t in &texts {
                let mut v = vec![0.0f32; dims];
                v[usize::from(t.contains('水') && dims > 1)] = 1.0;
                let vals = v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",");
                // NUL padding expands in JSON but is discarded during normalization.
                let tokens = if mode=="oversized" { 2 } else { t.chars().count().max(1) + 2 };
                rows.push(format!("{{\"values\":[{vals}],\"tokens\":{tokens},\"truncated\":false}}"));
            }
            writeln!(out, "{{\"event\":\"predictions\",\"rows\":[{}]}}", rows.join(",")).unwrap();
        }
        out.flush().unwrap();
    }
}
"#,
    )?;
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = Command::new(rustc)
        .args(["--edition=2024", "-O"])
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .output()
        .context("编译 mock_worker 失败")?;
    ensure!(
        output.status.success(),
        "rustc mock_worker failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    *slot = Some(exe.clone());
    Ok(exe)
}

struct MockEnv {
    dir: tempfile::TempDir,
    counter: PathBuf,
    pid_log: PathBuf,
}

impl MockEnv {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let counter = dir.path().join("spawns.txt");
        let pid_log = dir.path().join("pids.txt");
        Ok(Self {
            dir,
            counter,
            pid_log,
        })
    }

    fn spawns(&self) -> usize {
        fs::read_to_string(&self.counter)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
    }

    fn pids(&self) -> Vec<u32> {
        fs::read_to_string(&self.pid_log)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .collect()
    }

    fn make_local(
        &self,
        pool: &Arc<WarmPool>,
        backend: Backend,
        threads: usize,
        idle_timeout: Duration,
        mode: &'static str,
        (delay_ms, handshake_delay_ms): (u64, u64),
    ) -> Local {
        let mock_bin = mock_worker_binary().expect("mock worker binary");
        let counter = self.counter.clone();
        let pid_log = self.pid_log.clone();
        let mut local = Local::new(threads, backend);
        local.pool = Arc::clone(pool);
        local.idle_timeout = idle_timeout;
        local.test_spawn = Some(TestSpawn {
            program: mock_bin.clone(),
            builder: Arc::new(move |model, _threads, backend, _root| {
                let mut cmd = Command::new(&mock_bin);
                cmd.env("TF_MOCK_COUNTER", &counter)
                    .env("TF_MOCK_PID_LOG", &pid_log)
                    .env("TF_MOCK_MODE", mode)
                    .env("TF_MOCK_FINGERPRINT", model.fingerprint())
                    .env("TF_MOCK_DIMS", model.dimensions.to_string())
                    .env("TF_MOCK_DELAY_MS", delay_ms.to_string())
                    .env("TF_MOCK_HANDSHAKE_DELAY_MS", handshake_delay_ms.to_string());
                let engine = if backend.specialized_gpu() {
                    cmd.env("TF_MOCK_GPU", "1");
                    format!("{}+fp16+vk-coop", backend.cache_namespace())
                } else if backend == Backend::Rten {
                    textflow_neural::RTEN_ENGINE.to_owned()
                } else if backend == Backend::RtenParallel {
                    textflow_neural::RTEN_PARALLEL_ENGINE.to_owned()
                } else if backend.specialized() {
                    format!("{}+fp32+rten-f32", backend.cache_namespace())
                } else {
                    backend.name().to_owned()
                };
                cmd.env("TF_MOCK_ENGINE", engine);
                Ok(cmd)
            }),
        });
        local
    }
}

fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    pred()
}

fn sample_model(id: &str) -> &'static Model {
    textflow_models::model(id).unwrap()
}

fn sample_item(text: &str) -> Input {
    Input {
        text: text.into(),
        ..Default::default()
    }
}

fn sample_doc<'a>(id: &'a str, text: &'a str) -> Document<'a> {
    Document {
        id,
        title: id,
        text,
        tokens: &[],
        year: Some(2025),
        institution: "",
        kind: "",
        discipline: "",
        research_group: "",
    }
}

#[test]
fn warm_slot_reuses_cpu_and_vulkan_workers_across_local_instances() -> Result<()> {
    for backend in [Backend::Rten, Backend::SpecializedGpu] {
        let env = MockEnv::new()?;
        let pool = Arc::new(WarmPool::new(
            Duration::from_millis(20),
            Box::new(|_| false),
        ));
        let spec = sample_model("bge-small-zh-v1.5");
        let cache_file = env.dir.path().join("vectors.db");

        let mut p = Plan {
            embedding: Some(Default::default()),
            backend,
            query: "水资源".into(),
            ..Default::default()
        };
        p.analysis.search = true;
        let docs = [sample_doc("a", "这是水"), sample_doc("b", "普通文本")];

        let mut l1 = env.make_local(&pool, backend, 2, Duration::from_secs(5), "normal", (0, 0));
        let out1 = analyze(
            &p,
            &docs,
            &mut l1,
            Context {
                tokenize: &|s| vec![s.into()],
                cache: Some(&cache_file),
                refresh: None,
                check: &|| Ok(()),
                progress: &mut |_, _| {},
            },
        )?;
        assert_eq!(env.spawns(), 1);
        let first_pid = env.pids()[0];
        assert!(active_worker_pids().contains(&first_pid));
        drop(l1);

        // 第二次独立 Local 实例：文档全命中缓存，仅新查询 miss，复用同一子进程。
        p.query = "河流".into();
        let mut l2 = env.make_local(&pool, backend, 2, Duration::from_secs(5), "normal", (0, 0));
        let out2 = analyze(
            &p,
            &docs,
            &mut l2,
            Context {
                tokenize: &|s| vec![s.into()],
                cache: Some(&cache_file),
                refresh: None,
                check: &|| Ok(()),
                progress: &mut |_, _| {},
            },
        )?;
        assert_eq!(env.spawns(), 1);
        assert_eq!(out2.details["batches"][0]["cache_hits"], 2);
        assert_eq!(out2.details["batches"][1]["inferred"], 1);
        if backend.specialized_gpu() {
            let b1 = &out1.details["batches"][0];
            let b2 = &out2.details["batches"][0];
            assert_eq!(b1["gpu_profile"], "aa11-bb22");
            assert_eq!(b2["gpu_profile"], "aa11-bb22");
            assert_eq!(b2["cache_engine"], b1["cache_engine"]);
            assert!(b2["engine"].is_null());
            assert_eq!(out2.details["batches"][1]["engine"], b1["engine"]);
        } else {
            assert_eq!(
                out1.details["batches"][0]["engine"],
                textflow_neural::RTEN_ENGINE
            );
            assert_eq!(
                out2.details["batches"][1]["engine"],
                textflow_neural::RTEN_ENGINE
            );
        }
        assert_eq!(
            out1.tables["semantic_embedding"],
            out2.tables["semantic_embedding"]
        );

        // Vulkan 全命中时仍可跳过设备初始化并保持热槽。
        let mut l3 = env.make_local(&pool, backend, 2, Duration::from_secs(5), "normal", (0, 0));
        let out3 = analyze(
            &p,
            &docs,
            &mut l3,
            Context {
                tokenize: &|s| vec![s.into()],
                cache: Some(&cache_file),
                refresh: None,
                check: &|| Ok(()),
                progress: &mut |_, _| {},
            },
        )?;
        assert_eq!(env.spawns(), 1);
        assert_eq!(out3.details["batches"][0]["cache_hits"], 2);
        assert_eq!(out3.details["batches"][1]["cache_hits"], 1);
        assert!(out3.details["batches"][1]["engine"].is_null());
        drop(l3);

        // 直接调用 start 仍可复用同一个进程且跳过冷启。
        let mut l4 = env.make_local(&pool, backend, 2, Duration::from_secs(5), "normal", (0, 0));
        l4.configure_session(Some(&cache_file), false);
        let _ = l4.start(spec, &|| Ok(()))?;
        assert_eq!(env.spawns(), 1);
        if backend.specialized_gpu() {
            assert_eq!(l4.gpu_profile(), Some("aa11-bb22"));
        }
        l4.discard();
        assert!(!active_worker_pids().contains(&first_pid));
    }
    Ok(())
}

#[test]
fn evicts_on_model_backend_thread_scope_and_file_stamp_changes() -> Result<()> {
    let env = MockEnv::new()?;
    let pool = Arc::new(WarmPool::new(
        Duration::from_millis(20),
        Box::new(|_| false),
    ));
    let m1 = sample_model("bge-small-zh-v1.5");
    let m2 = sample_model("multilingual-e5-small");
    let root = env.dir.path().join("models");
    let model_dir = root.join(&m1.id);
    fs::create_dir_all(&model_dir)?;
    let receipt = model_dir.join("textflow-model.json");
    fs::write(&receipt, b"v1")?;

    let scope_a = env.dir.path().join("proj-a/vectors.db");
    let scope_b = env.dir.path().join("proj-b/vectors.db");

    let run_once = |model: &Model, backend: Backend, threads: usize, scope: &Path| -> Result<u32> {
        let mut local = env.make_local(
            &pool,
            backend,
            threads,
            Duration::from_secs(5),
            "normal",
            (0, 0),
        );
        local.set_root(&root);
        local.configure_session(Some(scope), false);
        local.start(model, &|| Ok(()))?;
        let pid = local.worker.as_ref().unwrap().child.id();
        local.finish();
        Ok(pid)
    };

    let p1 = run_once(m1, Backend::Rten, 2, &scope_a)?;
    assert_eq!(run_once(m1, Backend::Rten, 2, &scope_a)?, p1);
    assert_eq!(env.spawns(), 1);

    // 切换模型
    let p2 = run_once(m2, Backend::Rten, 2, &scope_a)?;
    assert_ne!(p2, p1);
    assert!(!active_worker_pids().contains(&p1));

    // 切换后端
    let p3 = run_once(m2, Backend::RtenParallel, 2, &scope_a)?;
    assert_ne!(p3, p2);
    assert!(!active_worker_pids().contains(&p2));

    // 切换线程数
    let p4 = run_once(m2, Backend::RtenParallel, 4, &scope_a)?;
    assert_ne!(p4, p3);
    assert!(!active_worker_pids().contains(&p3));

    // 切换项目缓存作用域
    let p5 = run_once(m2, Backend::RtenParallel, 4, &scope_b)?;
    assert_ne!(p5, p4);
    assert!(!active_worker_pids().contains(&p4));

    // 切换回 m1 后修改磁盘模型元数据，应立即驱逐重建
    let p6 = run_once(m1, Backend::Rten, 2, &scope_a)?;
    assert_ne!(p6, p5);
    assert!(!active_worker_pids().contains(&p5));
    fs::write(&receipt, b"v2-modified")?;
    let p7 = run_once(m1, Backend::Rten, 2, &scope_a)?;
    assert_ne!(p7, p6);
    assert!(!active_worker_pids().contains(&p6));

    pool.clear();
    assert!(!active_worker_pids().contains(&p7));
    Ok(())
}

#[test]
fn idle_timeout_reaps_warm_worker_and_rebuilds_on_next_call() -> Result<()> {
    let env = MockEnv::new()?;
    let pool = Arc::new(WarmPool::new(
        Duration::from_millis(20),
        Box::new(|_| false),
    ));
    let spec = sample_model("bge-small-zh-v1.5");

    let mut l1 = env.make_local(
        &pool,
        Backend::Rten,
        1,
        Duration::from_millis(120),
        "normal",
        (0, 0),
    );
    l1.start(spec, &|| Ok(()))?;
    let p1 = l1.worker.as_ref().unwrap().child.id();
    l1.finish();
    assert!(active_worker_pids().contains(&p1));

    assert!(
        wait_until(Duration::from_secs(2), || !active_worker_pids()
            .contains(&p1)),
        "idle worker was not reaped"
    );

    let mut l2 = env.make_local(
        &pool,
        Backend::Rten,
        1,
        Duration::from_millis(120),
        "normal",
        (0, 0),
    );
    l2.start(spec, &|| Ok(()))?;
    let p2 = l2.worker.as_ref().unwrap().child.id();
    assert_ne!(p2, p1);
    assert_eq!(env.spawns(), 2);
    l2.discard();
    assert!(!active_worker_pids().contains(&p2));
    Ok(())
}

#[test]
fn memory_pressure_reaps_idle_worker_and_low_budget_blocks_parking() -> Result<()> {
    let pressure = Arc::new(AtomicBool::new(false));
    let probe = Arc::clone(&pressure);
    let env = MockEnv::new()?;
    let pool = Arc::new(WarmPool::new(
        Duration::from_millis(20),
        Box::new(move |_| probe.load(Ordering::SeqCst)),
    ));
    let spec = sample_model("bge-small-zh-v1.5");

    let mut l1 = env.make_local(
        &pool,
        Backend::Rten,
        1,
        Duration::from_secs(30),
        "normal",
        (0, 0),
    );
    l1.start(spec, &|| Ok(()))?;
    let p1 = l1.worker.as_ref().unwrap().child.id();
    l1.finish();
    assert!(active_worker_pids().contains(&p1));

    pressure.store(true, Ordering::SeqCst);
    assert!(
        wait_until(Duration::from_secs(2), || !active_worker_pids()
            .contains(&p1)),
        "worker was not evicted under memory pressure"
    );
    pressure.store(false, Ordering::SeqCst);

    // 正常预算下驻留一个热槽，随后低预算调用应立刻驱逐既有热槽并拒绝再度保活。
    let mut l2 = env.make_local(
        &pool,
        Backend::Rten,
        1,
        Duration::from_secs(30),
        "normal",
        (0, 0),
    );
    l2.start(spec, &|| Ok(()))?;
    let p2 = l2.worker.as_ref().unwrap().child.id();
    l2.finish();
    assert!(active_worker_pids().contains(&p2));

    textflow_semantic::with_host_budget(Some(64 * 1024 * 1024), || -> Result<()> {
        let mut l3 = env.make_local(
            &pool,
            Backend::Rten,
            1,
            Duration::from_secs(30),
            "normal",
            (0, 0),
        );
        l3.start(spec, &|| Ok(()))?;
        let p3 = l3.worker.as_ref().unwrap().child.id();
        assert_ne!(p3, p2);
        assert!(!active_worker_pids().contains(&p2));
        l3.finish();
        assert!(!active_worker_pids().contains(&p3));
        Ok(())
    })?;
    Ok(())
}

#[test]
fn cancellation_kills_handshake_and_warm_request_without_leaving_worker() -> Result<()> {
    let env = MockEnv::new()?;
    let pool = Arc::new(WarmPool::new(
        Duration::from_millis(20),
        Box::new(|_| false),
    ));
    let spec = sample_model("bge-small-zh-v1.5");

    // 握手期间取消
    let mut l_cancel_start = env.make_local(
        &pool,
        Backend::Rten,
        1,
        Duration::from_secs(5),
        "normal",
        (0, 400),
    );
    let polls = AtomicUsize::new(0);
    let err = l_cancel_start
        .start(spec, &|| {
            if polls.fetch_add(1, Ordering::SeqCst) >= 2 {
                bail!("handshake cancelled");
            }
            Ok(())
        })
        .unwrap_err();
    assert!(err.to_string().contains("handshake cancelled"), "{err}");
    assert!(
        active_worker_pids().is_empty()
            || env.pids().iter().all(|p| !active_worker_pids().contains(p))
    );

    // 正常热驻留后，在请求过程中取消
    let mut l_warm = env.make_local(
        &pool,
        Backend::Rten,
        1,
        Duration::from_secs(5),
        "normal",
        (400, 0),
    );
    l_warm.start(spec, &|| Ok(()))?;
    let p_warm = l_warm.worker.as_ref().unwrap().child.id();
    l_warm.finish();

    let mut l_reuse = env.make_local(
        &pool,
        Backend::Rten,
        1,
        Duration::from_secs(5),
        "normal",
        (400, 0),
    );
    l_reuse.start(spec, &|| Ok(()))?;
    let polls = AtomicUsize::new(0);
    let err = l_reuse
        .predict(&[sample_item("水")], &|| {
            if polls.fetch_add(1, Ordering::SeqCst) >= 3 {
                bail!("request cancelled");
            }
            Ok(())
        })
        .unwrap_err();
    assert!(err.to_string().contains("request cancelled"), "{err}");
    assert!(!active_worker_pids().contains(&p_warm));

    // 下一次调用正常重建
    let mut l_ok = env.make_local(
        &pool,
        Backend::Rten,
        1,
        Duration::from_secs(5),
        "normal",
        (0, 0),
    );
    l_ok.start(spec, &|| Ok(()))?;
    let p_ok = l_ok.worker.as_ref().unwrap().child.id();
    assert_ne!(p_ok, p_warm);
    let rows = l_ok.predict(&[sample_item("水")], &|| Ok(()))?;
    assert_eq!(rows.len(), 1);
    l_ok.discard();
    assert!(!active_worker_pids().contains(&p_ok));
    Ok(())
}

#[test]
fn crash_recovery_rebuilds_once_and_rejects_identity_drift_or_fatal_errors() -> Result<()> {
    let spec = sample_model("bge-small-zh-v1.5");

    // (a) 空闲期间外部杀死子进程 -> 下次 start 自动重建。
    {
        let env = MockEnv::new()?;
        let pool = Arc::new(WarmPool::new(Duration::from_secs(30), Box::new(|_| false)));
        let mut l1 = env.make_local(
            &pool,
            Backend::Rten,
            1,
            Duration::from_secs(30),
            "normal",
            (0, 0),
        );
        l1.start(spec, &|| Ok(()))?;
        let p1 = l1.worker.as_ref().unwrap().child.id();
        // 模拟外部强杀：先取出杀死再放回池里（绕过正常 finish 活性过滤）。
        let mut w = l1.worker.take().unwrap();
        let meta = l1.meta.take().unwrap();
        let _ = w.child.kill();
        let _ = w.child.wait();
        pool.inner.state.lock().unwrap().entry = Some(WarmEntry {
            key: meta.key,
            stamp: meta.stamp,
            worker: w,
            expires_at: Instant::now() + Duration::from_secs(30),
        });
        let mut l2 = env.make_local(
            &pool,
            Backend::Rten,
            1,
            Duration::from_secs(30),
            "normal",
            (0, 0),
        );
        l2.start(spec, &|| Ok(()))?;
        let p2 = l2.worker.as_ref().unwrap().child.id();
        assert_ne!(p2, p1);
        assert_eq!(env.spawns(), 2);
        l2.discard();
    }

    // (b) 签出热进程后首请求突然 EOF 退出 -> 透明重建一次并成功重试。
    {
        let env = MockEnv::new()?;
        let pool = Arc::new(WarmPool::new(Duration::from_secs(30), Box::new(|_| false)));
        let mut l1 = env.make_local(
            &pool,
            Backend::Rten,
            1,
            Duration::from_secs(30),
            "crash_on_second_req",
            (0, 0),
        );
        l1.start(spec, &|| Ok(()))?;
        let p1 = l1.worker.as_ref().unwrap().child.id();
        assert_eq!(l1.predict(&[sample_item("水")], &|| Ok(()))?.len(), 1);
        l1.finish();

        let mut l2 = env.make_local(
            &pool,
            Backend::Rten,
            1,
            Duration::from_secs(30),
            "crash_on_second_req",
            (0, 0),
        );
        l2.start(spec, &|| Ok(()))?;
        assert_eq!(l2.worker.as_ref().unwrap().child.id(), p1);
        let rows = l2.predict(&[sample_item("水")], &|| Ok(()))?;
        assert_eq!(rows.len(), 1);
        let p2 = l2.worker.as_ref().unwrap().child.id();
        assert_ne!(p2, p1);
        assert_eq!(env.spawns(), 2);
        l2.discard();
        assert!(!active_worker_pids().contains(&p2));
    }

    // (b2) Vulkan 重建后 gpu_profile 漂移 -> 拒绝静音复用并立即丢弃。
    {
        let env = MockEnv::new()?;
        let pool = Arc::new(WarmPool::new(Duration::from_secs(30), Box::new(|_| false)));
        let mut l1 = env.make_local(
            &pool,
            Backend::SpecializedGpu,
            2,
            Duration::from_secs(30),
            "drift_gpu_profile_on_respawn",
            (0, 0),
        );
        l1.start(spec, &|| Ok(()))?;
        assert_eq!(l1.predict(&[sample_item("水")], &|| Ok(()))?.len(), 1);
        l1.finish();

        let mut l2 = env.make_local(
            &pool,
            Backend::SpecializedGpu,
            2,
            Duration::from_secs(30),
            "drift_gpu_profile_on_respawn",
            (0, 0),
        );
        l2.start(spec, &|| Ok(()))?;
        let err = l2.predict(&[sample_item("水")], &|| Ok(())).unwrap_err();
        assert!(
            err.to_string().contains("设备状态在重建后发生变化"),
            "{err}"
        );
        assert!(env.pids().iter().all(|p| !active_worker_pids().contains(p)));
    }

    // (c) Reply::Error / 畸形帧不重试，立即销毁且不放回热槽。
    for mode in ["error_on_second_req", "malformed_on_second_req"] {
        let env = MockEnv::new()?;
        let pool = Arc::new(WarmPool::new(Duration::from_secs(30), Box::new(|_| false)));
        let mut l1 = env.make_local(
            &pool,
            Backend::Rten,
            1,
            Duration::from_secs(30),
            mode,
            (0, 0),
        );
        l1.start(spec, &|| Ok(()))?;
        let p1 = l1.worker.as_ref().unwrap().child.id();
        assert_eq!(l1.predict(&[sample_item("水")], &|| Ok(()))?.len(), 1);
        l1.finish();

        let mut l2 = env.make_local(
            &pool,
            Backend::Rten,
            1,
            Duration::from_secs(30),
            mode,
            (0, 0),
        );
        l2.start(spec, &|| Ok(()))?;
        let err = l2.predict(&[sample_item("水")], &|| Ok(())).unwrap_err();
        assert!(!err.to_string().is_empty());
        assert_eq!(env.spawns(), 1, "{mode} must not retry");
        assert!(!active_worker_pids().contains(&p1));
        assert!(pool.inner.state.lock().unwrap().entry.is_none());
    }
    Ok(())
}

#[test]
fn full_recompute_isolates_and_discards_warm_slot_for_embedding_and_classification() -> Result<()> {
    let env = MockEnv::new()?;
    let pool = Arc::new(WarmPool::new(
        Duration::from_millis(20),
        Box::new(|_| false),
    ));
    let cache_file = env.dir.path().join("vectors.db");
    let docs = [sample_doc("a", "这是水")];

    let mut l1 = env.make_local(
        &pool,
        Backend::Rten,
        1,
        Duration::from_secs(30),
        "normal",
        (0, 0),
    );
    let p_emb = Plan {
        embedding: Some(Default::default()),
        ..Default::default()
    };
    analyze(
        &p_emb,
        &docs,
        &mut l1,
        Context {
            tokenize: &|s| vec![s.into()],
            cache: Some(&cache_file),
            refresh: None,
            check: &|| Ok(()),
            progress: &mut |_, _| {},
        },
    )?;
    let p1 = env.pids()[0];
    assert!(active_worker_pids().contains(&p1));

    // 全量复算向量：必须驱逐 p1、冷启新进程、结束后不留热槽。
    let mut l2 = env.make_local(
        &pool,
        Backend::Rten,
        1,
        Duration::from_secs(30),
        "normal",
        (0, 0),
    );
    let full = analyze(
        &p_emb,
        &docs,
        &mut l2,
        Context {
            tokenize: &|s| vec![s.into()],
            cache: Some(&cache_file),
            refresh: Some(crate::FreshVectors::default()),
            check: &|| Ok(()),
            progress: &mut |_, _| {},
        },
    )?;
    assert_eq!(full.details["batches"][0]["cache_hits"], 0);
    assert_eq!(env.spawns(), 2);
    let p2 = env.pids()[1];
    assert_ne!(p2, p1);
    assert!(!active_worker_pids().contains(&p1));
    assert!(!active_worker_pids().contains(&p2));

    // 纯分类（无 cache）全量复算同样必须隔离且驱逐旧热槽。
    let mut l3 = env.make_local(
        &pool,
        Backend::Rten,
        1,
        Duration::from_secs(30),
        "normal",
        (0, 0),
    );
    analyze(
        &p_emb,
        &[sample_doc("b", "新文档需要冷启")],
        &mut l3,
        Context {
            tokenize: &|s| vec![s.into()],
            cache: Some(&cache_file),
            refresh: None,
            check: &|| Ok(()),
            progress: &mut |_, _| {},
        },
    )?;
    let p3 = env.pids()[2];
    assert!(active_worker_pids().contains(&p3));

    let mut l4 = env.make_local(
        &pool,
        Backend::Rten,
        1,
        Duration::from_secs(30),
        "normal",
        (0, 0),
    );
    let p_cls = Plan {
        sentiment: true,
        ..Default::default()
    };
    let _ = analyze(
        &p_cls,
        &docs,
        &mut l4,
        Context {
            tokenize: &|s| vec![s.into()],
            cache: None,
            refresh: Some(crate::FreshVectors::default()),
            check: &|| Ok(()),
            progress: &mut |_, _| {},
        },
    );
    // 即使 mock 返回向量格式与 sentiment 维数不符而提前失败，p3 也必须被立刻驱逐回收。
    assert!(!active_worker_pids().contains(&p3));
    assert!(pool.inner.state.lock().unwrap().entry.is_none());
    Ok(())
}

#[test]
fn release_warm_worker_evicts_default_global_pool_immediately() -> Result<()> {
    let _guard = GLOBAL_POOL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    release_warm_worker();
    let env = MockEnv::new()?;
    let mut local = env.make_local(
        &DEFAULT_POOL,
        Backend::Rten,
        1,
        Duration::from_secs(45),
        "normal",
        (0, 0),
    );
    local.start(sample_model("bge-small-zh-v1.5"), &|| Ok(()))?;
    let pid = local.worker.as_ref().unwrap().child.id();
    local.finish();
    assert!(active_worker_pids().contains(&pid));
    release_warm_worker();
    assert!(!active_worker_pids().contains(&pid));
    Ok(())
}

struct MeasuredLocal {
    inner: Local,
    starts: Vec<f64>,
    last_pid: Option<u32>,
}

impl MeasuredLocal {
    fn new(threads: usize, backend: Backend) -> Self {
        Self {
            inner: Local::new(threads, backend),
            starts: Vec::new(),
            last_pid: None,
        }
    }
}

impl Runtime for MeasuredLocal {
    fn cache_namespace(&self, requested: Backend) -> Result<String> {
        self.inner.cache_namespace(requested)
    }
    fn gpu_profile(&self) -> Option<&str> {
        self.inner.gpu_profile()
    }
    fn start(&mut self, model: &Model, check: &Check<'_>) -> Result<String> {
        let t0 = Instant::now();
        let engine = self.inner.start(model, check)?;
        self.starts.push(t0.elapsed().as_secs_f64() * 1000.0);
        self.last_pid = self.inner.worker.as_ref().map(|w| w.child.id());
        Ok(engine)
    }
    fn predict(&mut self, items: &[Input], check: &Check<'_>) -> Result<Vec<Prediction>> {
        self.inner.predict(items, check)
    }
    fn group_size(&self) -> usize {
        self.inner.group_size()
    }
    fn predict_group(&mut self, group: BatchGroup, check: &Check<'_>) -> Result<Vec<Prediction>> {
        self.inner.predict_group(group, check)
    }
    fn predict_series(
        &mut self,
        groups: &mut dyn Iterator<Item = BatchGroup>,
        accept: &mut dyn FnMut(Vec<Prediction>) -> Result<()>,
        check: &Check<'_>,
    ) -> Result<()> {
        self.inner.predict_series(groups, accept, check)
    }
    fn finish(&mut self) {
        self.inner.finish();
    }
    fn discard(&mut self) {
        self.inner.discard();
    }
    fn configure_session(&mut self, cache_scope: Option<&Path>, full_recompute: bool) {
        self.inner.configure_session(cache_scope, full_recompute);
    }
}

#[test]
#[ignore = "requires local textflow-infer binary and verified model weights"]
fn real_model_warm_slot_startup_overhead_under_50ms() -> Result<()> {
    let _guard = GLOBAL_POOL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    release_warm_worker();
    let infer_bin = std::env::var_os("TEXTFLOW_INFER_BIN").context("请设置 TEXTFLOW_INFER_BIN")?;
    ensure!(Path::new(&infer_bin).is_file(), "TEXTFLOW_INFER_BIN 不存在");
    let test_vulkan = std::env::var("TEXTFLOW_TEST_VULKAN").as_deref() == Ok("1");
    let mut backends = vec![Backend::Rten, Backend::Specialized];
    if test_vulkan {
        backends.push(Backend::SpecializedGpu);
    }
    let docs = [
        sample_doc("d1", "城市轨道交通与绿色低碳出行能够有效缓解高峰通勤拥堵。"),
        sample_doc("d2", "新能源汽车动力电池回收体系需要完善的标准与追踪机制。"),
        sample_doc("d3", "区域水资源优化配置应兼顾生态流量保障与农业灌溉效率。"),
        sample_doc(
            "d4",
            "人工智能辅助文献计量分析可以提升大规模文本分类的可复现性。",
        ),
    ];
    let queries = [
        "地铁通勤效率",
        "动力电池回收",
        "生态水资源",
        "文献分类方法",
        "绿色交通政策",
    ];

    for backend in backends {
        release_warm_worker();
        let dir = tempfile::tempdir()?;
        let cache = dir.path().join("vectors.db");
        let mut plan = Plan {
            embedding: Some(Default::default()),
            backend,
            query: "低碳城市交通".into(),
            ..Default::default()
        };
        plan.analysis.search = true;
        plan.bind()?;

        let mut cold_rt = MeasuredLocal::new(4, backend);
        let t0 = Instant::now();
        let cold = analyze(
            &plan,
            &docs,
            &mut cold_rt,
            Context {
                tokenize: &|s| s.split_whitespace().map(str::to_owned).collect(),
                cache: Some(&cache),
                refresh: None,
                check: &|| Ok(()),
                progress: &mut |_, _| {},
            },
        )?;
        let cold_total_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let cold_start_ms = cold_rt.starts[0];
        let cold_batch0_ms = cold.details["batches"][0]["duration_ms"]
            .as_f64()
            .unwrap_or(0.0);
        let cold_query_ms = cold.details["batches"][1]["duration_ms"]
            .as_f64()
            .unwrap_or(0.0);
        let cold_pid = cold_rt.last_pid.context("冷启动应存在工作进程 PID")?;
        drop(cold_rt);

        let mut warm_starts = Vec::new();
        let mut warm_totals = Vec::new();
        let mut warm_queries = Vec::new();
        for q in queries {
            plan.query = q.into();
            let mut rt = MeasuredLocal::new(4, backend);
            let t = Instant::now();
            let warm = analyze(
                &plan,
                &docs,
                &mut rt,
                Context {
                    tokenize: &|s| s.split_whitespace().map(str::to_owned).collect(),
                    cache: Some(&cache),
                    refresh: None,
                    check: &|| Ok(()),
                    progress: &mut |_, _| {},
                },
            )?;
            warm_totals.push(t.elapsed().as_secs_f64() * 1000.0);
            warm_queries.push(
                warm.details["batches"][1]["duration_ms"]
                    .as_f64()
                    .unwrap_or(0.0),
            );
            assert_eq!(warm.details["batches"][0]["cache_hits"], docs.len());
            assert_eq!(warm.details["batches"][1]["inferred"], 1);
            assert_eq!(
                rt.last_pid,
                Some(cold_pid),
                "{backend:?} 应复用同一个保活进程"
            );
            let s = rt.starts[0];
            assert!(s <= 50.0, "{backend:?} 热启动开销 {s:.3} ms 超过 50 ms");
            warm_starts.push(s);
            if backend.specialized_gpu() {
                assert_eq!(
                    warm.details["batches"][0]["gpu_profile"],
                    cold.details["batches"][0]["gpu_profile"]
                );
            }
        }
        warm_starts.sort_by(f64::total_cmp);
        warm_totals.sort_by(f64::total_cmp);
        warm_queries.sort_by(f64::total_cmp);
        println!(
            "backend={backend:?} cold_pid={cold_pid} cold_start_ms={cold_start_ms:.3} cold_batch0_ms={cold_batch0_ms:.3} cold_query_ms={cold_query_ms:.3} cold_total_ms={cold_total_ms:.3} warm_start_median_ms={:.3} warm_start_max_ms={:.3} warm_query_median_ms={:.3} warm_total_median_ms={:.3}",
            warm_starts[warm_starts.len() / 2],
            warm_starts[warm_starts.len() - 1],
            warm_queries[warm_queries.len() / 2],
            warm_totals[warm_totals.len() / 2],
        );

        // 全量复算：必须更换 PID 且缓存命中为 0，结束后回收。
        let mut full_rt = MeasuredLocal::new(4, backend);
        let full = analyze(
            &plan,
            &docs,
            &mut full_rt,
            Context {
                tokenize: &|s| s.split_whitespace().map(str::to_owned).collect(),
                cache: Some(&cache),
                refresh: Some(crate::FreshVectors::default()),
                check: &|| Ok(()),
                progress: &mut |_, _| {},
            },
        )?;
        assert_eq!(full.details["batches"][0]["cache_hits"], 0);
        let full_pid = full_rt.last_pid.context("全量复算应启动新工作进程")?;
        assert_ne!(full_pid, cold_pid);
        assert!(!active_worker_pids().contains(&cold_pid));
        assert!(!active_worker_pids().contains(&full_pid));
    }
    release_warm_worker();
    assert!(active_worker_pids().is_empty());
    Ok(())
}

// Real worker, already loaded, with a new empty SQLite cache for each trial.
// Keep partitioning and output validation inside the timed request.
#[test]
#[ignore = "requires a release worker, Vulkan and verified BGE-Small weights"]
fn vulkan_group_cache_misses() -> Result<()> {
    use sha2::{Digest, Sha256};
    let _guard = GLOBAL_POOL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let model = sample_model("bge-small-zh-v1.5");
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("vectors.db");
    let backend = Backend::SpecializedGpu;
    let mut runtime = Local::new(6, backend);
    runtime.set_idle_timeout(Duration::ZERO);
    let inputs: Vec<_> = (0..2048)
        .map(|i| {
            sample_item(&format!(
                "城市轨道交通与绿色低碳出行的通勤效率分析第{i:04}号"
            ))
        })
        .collect();
    let mut session = crate::batch::Batches {
        cache_namespace: runtime.cache_namespace(backend)?,
        runtime: &mut runtime,
        cache: None,
        active: None,
        engine: None,
        audit: vec![],
        backend,
        batch_size: 16,
        check: &|| Ok(()),
        full_recompute: false,
        completed: false,
    };
    session.run(model, &inputs[..96], &mut |_, _| {})?;
    session.cache = Some(crate::cache::VectorCache::open(&db, None)?);
    let start = Instant::now();
    let result = session.run(model, &inputs, &mut |_, _| {})?;
    let ms = start.elapsed().as_secs_f64() * 1000.;
    let details = &session.audit[1];
    assert!(details["cache_warning"].is_null());
    assert_eq!(details["cache_hits"], 0);
    assert_eq!(details["inferred"], 2048);
    assert!(details["groups"].as_u64().unwrap() >= 2);
    let mut digest = Sha256::new();
    for row in &result {
        digest.update((row.tokens as u64).to_le_bytes());
        for x in &row.values {
            digest.update(x.to_le_bytes());
        }
    }
    println!(
        "VULKAN {ms} {} {:02x?} {} {}",
        details["groups"],
        &digest.finalize()[..],
        details["engine"],
        details["gpu_profile"]
    );
    session.cache = None;
    session.cache = Some(crate::cache::VectorCache::open(&db, None)?);
    let hits = session.run(model, &inputs, &mut |_, _| {})?;
    assert_eq!(session.audit[2]["cache_hits"], 2048);
    assert!(
        result
            .iter()
            .zip(hits)
            .all(|(a, b)| a.tokens == b.tokens && a.values == b.values)
    );
    Ok(())
}

fn sample_group(text: &str, n: usize) -> BatchGroup {
    BatchGroup {
        batches: vec![Batch {
            items: vec![sample_item(text); n],
        }],
    }
}

#[test]
fn duplex_series_orders_large_frames_and_drops_bad_or_cancelled_sessions() -> Result<()> {
    let pool = Arc::new(WarmPool::new(
        Duration::from_millis(20),
        Box::new(|_| false),
    ));
    let spec = sample_model("bge-small-zh-v1.5");
    for mode in [
        "require_pair",
        "normal",
        "malformed_on_second_req",
        "error_on_second_req",
        "crash_on_second_req_always",
        "cancel",
    ] {
        let env = MockEnv::new()?;
        let mut local = env.make_local(
            &pool,
            Backend::SpecializedGpu,
            6,
            Duration::from_secs(5),
            mode,
            (0, 0),
        );
        local.start(spec, &|| Ok(()))?;
        let pid = local.worker.as_ref().unwrap().child.id();
        let big = "水".repeat(1024);
        let inputs = [sample_group(&big, 64), sample_group(&"a".repeat(3072), 64)];
        let mut seen = Vec::new();
        let stop = AtomicBool::new(false);
        let now = Instant::now();
        let result = local.predict_series(
            &mut inputs.into_iter(),
            &mut |rows| {
                assert_eq!(rows.len(), 64);
                seen.push(rows[0].values[1]);
                if mode == "cancel" {
                    stop.store(true, Ordering::SeqCst);
                }
                Ok(())
            },
            &|| {
                ensure!(!stop.load(Ordering::SeqCst), "cancelled");
                ensure!(now.elapsed() < Duration::from_secs(10), "IPC deadline");
                Ok(())
            },
        );
        if matches!(mode, "normal" | "require_pair") {
            result?;
            assert_eq!(seen, [1., 0.]);
            local.discard();
        } else {
            let err = result.unwrap_err();
            if mode == "cancel" {
                assert!(err.to_string().contains("cancelled"));
            }
            assert!(local.worker.is_none());
        }
        assert!(!active_worker_pids().contains(&pid));
    }
    Ok(())
}

#[test]
fn series_drains_compact_replies_before_oversized_group_fallback() -> Result<()> {
    let env = MockEnv::new()?;
    let pool = Arc::new(WarmPool::new(
        Duration::from_millis(20),
        Box::new(|_| false),
    ));
    let mut local = env.make_local(
        &pool,
        Backend::SpecializedGpu,
        6,
        Duration::ZERO,
        "oversized",
        (0, 0),
    );
    local.start(sample_model("bge-small-zh-v1.5"), &|| Ok(()))?;
    let big = sample_group(&"\0".repeat(256 * 1024), 6);
    let mut input = [
        sample_group("水", 1),
        BatchGroup {
            batches: vec![big.batches[0].clone(); 2],
        },
        sample_group("a", 2),
    ]
    .into_iter();
    let mut counts = vec![];
    local.predict_series(
        &mut input,
        &mut |rows| {
            counts.push(rows.len());
            Ok(())
        },
        &|| Ok(()),
    )?;
    assert_eq!(counts, [1, 12, 2]);
    Ok(())
}
