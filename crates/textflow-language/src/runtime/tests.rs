use super::*;
use crate::Backend;
use std::sync::atomic::{AtomicUsize, Ordering};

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
    assert!(Backend::Directml.accepts("directml/1.15.4+ort/1.24.4"));
    assert!(!Backend::Ort.accepts("directml/1.15.4+ort/1.24.4"));
    assert!(!Backend::Directml.accepts("ort/1.24.4"));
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
            input,
            output,
            gpu_profile: None,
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
