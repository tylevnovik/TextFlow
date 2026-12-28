use super::*;
use std::cell::Cell;

fn sample(available: u64) -> Memory {
    Memory {
        total_bytes: 16 * 1024 * MIB,
        available_bytes: available,
    }
}

#[test]
fn monitored_analysis_delivers_the_execution_decision_once_before_work() -> Result<()> {
    let query = || {
        serde_json::from_value::<Query>(serde_json::json!({
            "documents":[{"doc_id":"1","raw_text":"one two three"}]
        }))
    };
    let mut decisions = vec![];
    let mut started = false;
    let snap = crate::Snapshot::capture(query()?, std::io::sink())?;
    let report = snap.analyze_monitored(None, &Default::default(), |e| match e {
        crate::AnalysisEvent::Admission(d) => {
            assert!(!started);
            decisions.push(serde_json::json!(d));
        }
        crate::AnalysisEvent::Progress(..) => started = true,
    })?;
    assert!(started);
    assert_eq!(
        decisions,
        vec![serde_json::json!(report.resources.unwrap())]
    );
    if memory().is_some() {
        let control = crate::RunControl::default().with_memory_reserve_mib(Some(1 << 32));
        let mut denied = 0;
        let result = crate::analyze_monitored(query()?, &control, |event| match event {
            crate::AnalysisEvent::Admission(d) => {
                assert_eq!(d.mode, Mode::Blocked);
                denied += 1;
            }
            crate::AnalysisEvent::Progress(..) => panic!("blocked request started analysis"),
        });
        assert_eq!(denied, 1);
        assert!(result.unwrap_err().to_string().contains("内存预算不足"));
    }
    Ok(())
}
fn forecast(full: u64, low: u64) -> Forecast {
    let cost = |bytes, threads| Estimate {
        threads,
        parts: vec![Cost {
            label: "共现".to_owned(),
            bytes,
            advice: "缩小窗口。".to_owned(),
        }],
        ..Default::default()
    };
    Forecast {
        normal: cost(full, 6),
        serial: cost(low, 1),
        intermediate: vec![],
        loaded_bytes: 0,
    }
}

#[test]
fn exact_boundaries_and_no_retry_after_start() -> Result<()> {
    let f = forecast(800, 400);
    let floor = reserve(sample(0).total_bytes);
    for (available, expected) in [
        (0, Mode::Blocked),
        (floor - 1, Mode::Blocked),
        (floor, Mode::Blocked),
        (floor + 399, Mode::Blocked),
        (floor + 400, Mode::Serial),
        (floor + 799, Mode::Serial),
        (floor + 800, Mode::Normal),
    ] {
        let decision = f.decide(Budget::new(Some(sample(available)), None));
        assert_eq!(decision.mode, expected);
        let starts = Cell::new(0);
        let result = decision.run(|| {
            starts.set(starts.get() + 1);
            if expected == Mode::Serial {
                assert_eq!(runtime::threads(), 1);
            }
            Ok(())
        });
        assert_eq!(result.is_err(), expected == Mode::Blocked);
        assert_eq!(starts.get(), u8::from(expected != Mode::Blocked));
        if expected == Mode::Blocked {
            let msg = result.unwrap_err().to_string();
            assert!(msg.contains("预算不足") && msg.contains("本次可用"));
        }
    }
    Ok(())
}

#[test]
fn maximize_parallelism_within_the_reserve_and_do_not_forge_missing_readings() {
    let mut f = forecast(500 * MIB, 300 * MIB);
    for (t, n) in [(5, 440), (4, 440), (3, 400), (2, 340)] {
        let mut candidate = f.normal.clone();
        candidate.threads = t;
        candidate.parts[0].bytes = n * MIB;
        f.intermediate.push(candidate);
    }
    let limited = Budget::new(Some(sample(8 << 30)), Some(8192));
    assert_eq!(f.decide(limited).mode, Mode::Blocked);
    let low = Budget::new(Some(sample(400 * MIB)), Some(32 << 10));
    assert_eq!(low.usable_bytes, Some(0));
    let capped = Budget::new(Some(sample(1424 * MIB)), Some(1024));
    assert_eq!(f.decide(capped).mode, Mode::Reduced);
    assert_eq!(f.decide(capped).estimate.threads, 3);
    let wider = Budget::new(Some(sample(1464 * MIB)), Some(1024));
    assert_eq!(f.decide(wider).estimate.threads, 5);
    assert_eq!(
        f.decide(Budget::new(Some(sample(8 << 30)), None))
            .estimate
            .threads,
        6
    );
    let unknown = f.decide(Budget::system(None));
    assert!(unknown.summary().contains("无法读取"));
    assert_eq!(unknown.mode, Mode::Normal);
    assert_eq!(Budget::system(Some(sample(u64::MAX))).usable_bytes, None);
    assert!(check_read(capped, 400 * MIB, "读取").is_ok());
    assert!(check_read(capped, 400 * MIB + 1, "读取").is_err());
}
#[test]
fn total_and_limit_arithmetic_is_bounded() {
    assert_eq!(reserve(1024 * MIB), 256 * MIB);
    assert_eq!(reserve(4 << 30), 1024 * MIB);
    assert_eq!(reserve(12 << 30), 2 << 30);
    assert_eq!(reserve(64 << 30), 8 << 30);
    assert_eq!(reserve(100_289_400 * 1024), 12 << 30);
    for bad in ["", "0", "-8", "1.2", "18446744073709551615"] {
        assert!(parse_mib(bad).is_err());
    }
    assert_eq!(parse_mib(" 12 ").unwrap(), 12);
    let mut f = forecast(u64::MAX, 10);
    f.normal.parts.push(Cost {
        bytes: u64::MAX,
        ..Default::default()
    });
    assert_eq!(f.normal.bytes(), u64::MAX);
}

#[test]
fn loaded_request_is_not_reserved_twice() {
    let q: Query = serde_json::from_value(serde_json::json!({
        "documents":[{"doc_id":"a","raw_text":"solar wind ".repeat(20000)}]
    }))
    .unwrap();
    let loaded = Forecast::query(&q);
    let preview = Forecast::new(measure(&q), &q.options, runtime::limit());
    assert_eq!(loaded.normal.bytes(), preview.normal.bytes());
    let need = loaded.normal.bytes() - loaded.normal.request_bytes;
    let budget = Budget::new(Some(sample(2 * 1024 * MIB + need)), Some(2048));
    let d = loaded.decide(budget);
    assert_eq!(d.mode, Mode::Normal);
    assert_eq!(d.additional_bytes, need);
    assert_eq!(d.additional_bytes + d.loaded_bytes, d.estimated_bytes);
    assert_eq!(preview.decide(budget).mode, Mode::Blocked);
}
#[test]
fn reduced_execution_keeps_real_tables_and_releases_the_task_pool() -> Result<()> {
    let docs = (0..64)
        .map(|i| {
            serde_json::json!({
                "doc_id":format!("p{i}"),
                "raw_text":"solar panels on renewable energy batteries ".repeat(12)
            })
        })
        .collect::<Vec<_>>();
    let input = serde_json::json!({
        "documents":docs,
        "options":{"frequency":false,"term_document":false,"term_year":false,
                   "cooccurrence":false,"include_tokens":true,"enable_ngrams":true}
    });
    let query = || serde_json::from_value::<Query>(input.clone());
    let q = query()?;
    let ambient = runtime::effective_limit();
    let normal = crate::analyze(query()?)?;
    let size = measure(&q);
    let f = Forecast::new(size, &q.options, 6);
    let minimum = reserve(sample(0).total_bytes);
    for n in 1..=6 {
        let need = estimate(size, &q.options, n).bytes();
        let d = f.decide(Budget::system(Some(sample(minimum + need))));
        assert_eq!(d.estimate.threads, n);
        assert_eq!(
            d.mode,
            match n {
                1 => Mode::Serial,
                6 => Mode::Normal,
                _ => Mode::Reduced,
            }
        );
        let report = d.run(|| crate::analyze(query()?))?;
        let actual = if n < 6 { ambient.min(n) } else { ambient };
        assert_eq!(report.resources.unwrap().requested_threads, actual);
        assert_eq!(report.parallelism, actual);
        assert_eq!(report.input_sha256, normal.input_sha256);
        assert_eq!(
            serde_json::to_vec(&report.tables)?,
            serde_json::to_vec(&normal.tables)?
        );
        assert_eq!(runtime::effective_limit(), ambient);
    }
    Ok(())
}
#[test]
fn independent_branches_take_turns_before_sacrificing_workers() -> Result<()> {
    let columns = (0..96)
        .map(|i| {
            serde_json::json!({
                "doc_id":format!("x{i}"),
                "filtered_tokens":(0..256).map(|n|format!("w{}",(n+i)%512)).collect::<Vec<_>>()
            })
        })
        .collect::<Vec<_>>();
    let input = serde_json::json!({
        "stage":"filtered","documents":columns,
        "options":{"keywords":true,"keyword_method":"tfidf","frequency":true,
         "term_document":false,"cooccurrence":true,"top_k_per_doc":3,
         "network":{"community_method":"label_propagation","link_prediction_top_n":20}}
    });
    let query = || serde_json::from_value::<Query>(input.clone());
    let q = query()?;
    let measured = measure(&q);
    let f = Forecast::new(measured, &q.options, 6);
    let staggered = estimate::scheduled(measured, &q.options, 6, true);
    assert!(staggered.bytes() < f.normal.bytes());
    let gate = f.decide(Budget::system(Some(sample(
        reserve(sample(0).total_bytes) + staggered.bytes(),
    ))));
    assert_eq!(gate.mode, Mode::Staggered);
    assert_eq!(gate.estimate.threads, 6);
    assert!(gate.estimate.sequential_branches);
    let control = crate::RunControl::default();
    assert!(!control.parallel_branches(2_000_001, 2_000_000));
    let normal = control.scheduled(&f.decide(Budget::system(Some(sample(9 << 30)))));
    assert!(normal.parallel_branches(2_000_001, 2_000_000));
    let limited = control.scheduled(&gate);
    assert!(!limited.parallel_branches(24_576, 2_000_000));
    assert!(!limited.overlap_branches());
    assert!(normal.overlap_branches());
    let run = |control: &crate::RunControl| {
        crate::run_impl(
            query()?,
            None,
            &mut crate::Cache::None,
            None,
            control,
            &mut |_, _| {},
        )
    };
    let a = run(&normal)?;
    let b = run(&limited)?;
    assert_eq!(a.parallelism, b.parallelism);
    assert_eq!(a.parallel_branches, runtime::threads() > 1);
    assert!(!b.parallel_branches);
    assert_eq!(
        a.operations["build_network"].details["parallel"],
        runtime::threads() > 1
    );
    assert_eq!(b.operations["build_network"].details["parallel"], false);
    assert_eq!(
        serde_json::to_vec(&a.tables)?,
        serde_json::to_vec(&b.tables)?
    );
    Ok(())
}

#[test]
fn restoring_a_verified_request_needs_no_second_model_and_no_double_charging() {
    let low = Budget::new(Some(sample(2056 * MIB)), Some(2048));
    let mut f = forecast(512 * MIB, 400 * MIB);
    f.loaded_bytes = 4 * MIB;
    let cold = f.decide(low);
    assert_eq!(cold.mode, Mode::Blocked);
    let warm = Forecast::reissue(&cold, 5 * MIB, 2 * MIB, 4).decide(low);
    assert_eq!(warm.mode, Mode::Normal);
    assert!(warm.estimate.reissue);
    assert_eq!(warm.additional_bytes, 7 * MIB);
    assert_eq!(warm.estimated_bytes, 11 * MIB);
    assert!(warm.summary().contains("复用"));
    let too_big = Forecast::reissue(&cold, 12 * MIB, MIB, 4).decide(low);
    assert_eq!(too_big.mode, Mode::Blocked);
    assert!(cold.ensure_allowed().is_err());
}
