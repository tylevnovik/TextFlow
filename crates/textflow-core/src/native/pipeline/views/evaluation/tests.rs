use super::*;
use crate::workflow::{Edge, Workflow, registry};
use std::fmt::Write;
use textflow_kernels::runtime;

fn branches(rows: usize, failure: bool) -> Result<Plan> {
    let mut graph = Workflow::default();
    let mut table = String::from("id,tf,year");
    for i in 0..rows {
        write!(&mut table, "\nd{i},{},{}", (i * 577) % 4999, 1980 + i % 43)?;
    }
    let add = |g: &mut Workflow, kind| g.add(registry().get(kind).unwrap(), Default::default());
    let source = add(&mut graph, "table_input");
    graph.node_mut(&source).unwrap().config["table_text"] = table.into();
    for i in 0..8 {
        let sort = add(&mut graph, "sort_rows");
        let n = graph.node_mut(&sort).unwrap();
        n.config["field"] = if failure && i == 1 {
            "missing"
        } else if i % 2 == 0 {
            "tf"
        } else {
            "year"
        }
        .into();
        n.config["order_type"] = "numeric".into();
        n.config["limit"] = (rows - i).into();
        let port = n.inputs[0].port_id.clone();
        let out = n.outputs[0].port_id.clone();
        graph.edges.push(Edge {
            edge_id: format!("sort{i}"),
            from_node: source.clone(),
            from_port: "source_rows".into(),
            to_node: sort.clone(),
            to_port: port,
            ..Default::default()
        });
        if failure && i == 1 {
            let select = add(&mut graph, "select_columns");
            let n = graph.node_mut(&select).unwrap();
            n.config["columns"] = "tf".into();
            let port = n.inputs[0].port_id.clone();
            graph.edges.push(Edge {
                edge_id: "blocked".into(),
                from_node: sort,
                from_port: out,
                to_node: select,
                to_port: port,
                ..Default::default()
            });
        }
    }
    Plan::compile(graph)
}

fn run(
    plan: &Plan,
    threads: usize,
    root: &std::path::Path,
    incremental: Option<bool>,
) -> Result<Evaluation> {
    let db = Connection::open_in_memory()?;
    let ck = Checkpoints::new(
        root,
        if incremental == Some(true) {
            "run-warm"
        } else {
            "run-cold"
        },
        incremental.unwrap_or(false),
        incremental.is_some(),
    );
    runtime::with_threads(threads, || {
        evaluate(plan, &db, None, &RunControl::default(), ck)
    })
    .map_err(anyhow::Error::msg)?
}

fn digest(output: &Evaluation) -> Result<String> {
    let views = output
        .views
        .iter()
        .map(|v| {
            let mut op = v.operation();
            op.duration_ms = 0.;
            (&v.node, &v.key, &*v.frame, op)
        })
        .collect::<Vec<_>>();
    textflow_compute::fingerprint(&(&output.problems.0, views))
}

#[test]
fn ordered_siblings_keep_failures_local_and_checkpoints_compatible() -> Result<()> {
    let plan = branches(128, true)?;
    let a = tempfile::tempdir()?;
    let b = tempfile::tempdir()?;
    for mode in [None, Some(false), Some(true)] {
        let serial = run(&plan, 1, a.path(), mode)?;
        let parallel = run(&plan, 4, b.path(), mode)?;
        assert_eq!(serial.problems.0.len(), 2);
        assert!(serial.problems.0.values().any(|v| v.0 == "blocked"));
        assert_eq!(serial.views.len(), 8);
        assert_eq!(digest(&serial)?, digest(&parallel)?);
        if mode == Some(true) {
            assert_eq!(
                parallel
                    .views
                    .iter()
                    .filter(|v| v.source.as_deref() == Some("run-cold"))
                    .count(),
                7
            );
        }
    }
    Ok(())
}

#[test]
fn final_reader_returns_quota_and_frame_digest_uses_original_bytes() -> Result<()> {
    let frame = Arc::new(Frame::from_rows(vec![json!({"id": "文档", "值": 1.2})])?);
    let mut old = vec![];
    let mut new = vec![];
    frame.write_checkpoint(&mut old)?;
    let key = frame.write_checkpoint_digest(&mut new)?;
    assert_eq!(old, new);
    assert_eq!(key, textflow_compute::fingerprint(&*frame)?);
    let mut ports = HashMap::from([("a".into(), frame)]);
    let mut r = Readers {
        remaining: HashMap::from([("a".into(), 2)]),
        cells: HashMap::from([("a".into(), 8_000_000)]),
        active: 8_000_000,
    };
    r.release(&["a".into()], &mut ports);
    assert_eq!(r.active, 8_000_000);
    r.release(&["a".into()], &mut ports);
    assert_eq!(r.active, 0);
    assert!(ports.is_empty());
    Ok(())
}

#[test]
#[ignore = "release timing, use TEXTFLOW_THREADS=6"]
fn independent_views_probe() -> Result<()> {
    let root = tempfile::tempdir()?;
    let plan = branches(12000, false)?;
    let mut times = [Vec::new(), Vec::new()];
    let mut expected = None;
    for i in 0..8 {
        for slot in [i % 2, 1 - i % 2] {
            let start = Instant::now();
            let out = run(&plan, [1, 6][slot], root.path(), None)?;
            let elapsed = start.elapsed().as_secs_f64() * 1000.;
            ensure!(
                out.views.len() == 9 && out.problems.is_empty(),
                "incomplete"
            );
            let value = digest(&out)?;
            assert_eq!(expected.get_or_insert_with(|| value.clone()), &value);
            if i > 0 {
                times[slot].push(elapsed);
            }
        }
    }
    let [a, b] = times.clone().map(|mut v| {
        v.sort_by(f64::total_cmp);
        v[3]
    });
    println!(
        "views {times:?}, median {a} -> {b} ms, reduction {}%",
        100. * (1. - b / a)
    );
    Ok(())
}
