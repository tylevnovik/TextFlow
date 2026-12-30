//! Synthetic topology probes only in the capture binary. Use real registered
//! operations, actual GPUI pointer events and window drawing. Never save a
//! benchmark graph in a project or include a benchmark in the samples.
use super::*;
use capture::Pointer;
use std::time::Instant;
use workflow::Position;

#[derive(Clone, Copy, Debug)]
enum Shape {
    Fan,
    Chain,
    Merge,
    Folded,
}
impl Shape {
    fn setup(self, ws: &Workspace, mut g: Workflow, count: usize) -> Result<Workflow> {
        let mut ids = Vec::<String>::new();
        for i in 0..count {
            let (kind, col, row, parents) = match (self, i) {
                (_, 0) => ("table_input", 0, 0, vec![]),
                (Self::Fan, _) => ("select_columns", 1, i - 1, vec![0]),
                (Self::Folded, _) => ("select_columns", i / 6, i % 6, vec![i - 1]),
                (Self::Chain, _) => ("select_columns", i, 0, vec![i - 1]),
                (Self::Merge, _) => {
                    let x = (i - 1) / 4 * 3;
                    match i % 4 {
                        1 => ("select_columns", x + 1, 0, vec![i - 1]),
                        2 => ("select_columns", x + 1, 1, vec![i - 2]),
                        3 => ("append_rows", x + 2, 0, vec![i - 2, i - 1]),
                        _ => ("unique_rows", x + 3, 0, vec![i - 1]),
                    }
                }
            };
            let def = ws
                .definition(kind)
                .context("benchmark operator unavailable")?;
            let id = g.add(
                def,
                Position {
                    x: 40. + 460. * col as f32,
                    y: 100. + 330. * row as f32,
                },
            );
            if i == 0 {
                g.node_mut(&id).unwrap().config["table_text"] =
                    "table,items\nfrequency_table,398".into();
            } else if kind == "unique_rows" {
                g.node_mut(&id).unwrap().config["keys"] = "table".into();
            }
            for (source, input) in parents.into_iter().zip(&def.inputs) {
                let port = g.nodes[source].outputs[0].port_id.clone();
                g.connect(
                    &ids[source],
                    &port,
                    &id,
                    &input.port_id,
                    &ws.port_compatibility,
                )?;
            }
            ids.push(id);
        }
        if matches!(self, Self::Folded) {
            for (i, subset) in ids.chunks(6).enumerate().filter(|(_, set)| set.len() >= 2) {
                g.group(&format!("字段整理 {}", i + 1), subset)?;
            }
        }
        Ok(g)
    }
}

impl Host {
    /// Dispatch into the window, flush the normal app effects, then build
    /// and paint a complete frame. Excludes the test harness's PNG readback,
    /// the external compositor, and the physical display's refresh interval.
    fn event_frame(
        &self,
        events: &[(Pointer, Point<Pixels>)],
        cx: &mut AsyncApp,
    ) -> Result<(f64, f64)> {
        let start = Instant::now();
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| {
                for &(event, at) in events {
                    event.dispatch(at, w, cx);
                }
            })
        })?;
        let dispatch = start.elapsed().as_secs_f64() * 1000.;
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| {
                w.refresh();
                w.draw(cx).clear(cx);
            })
        })?;
        Ok((dispatch, start.elapsed().as_secs_f64() * 1000.))
    }
    pub(super) async fn graph_scale(&self, cx: &mut AsyncApp) -> Result<()> {
        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        self.enter("name", "画布交互验证", cx)?;
        self.submit(cx).await?;
        let (ws, empty) = self.update(cx, |s, w, cx| {
            s.go(Page::Workflow, w, cx);
            (s.ws.clone(), s.graph.draft.clone())
        })?;
        ensure!(empty.nodes.is_empty() && empty.edges.is_empty());
        let mut csv = csv::Writer::from_path(self.output.join("graph-frames.csv"))?;
        csv.write_record([
            "layout",
            "shape",
            "nodes",
            "action",
            "iteration",
            "dispatch_ms",
            "frame_ms",
            "check_ms",
        ])?;
        const WARM: usize = 4;
        const DRAWS: usize = 24;
        use Shape::*;
        for count in [35, 100, 300, 600] {
            for shape in [Fan, Chain, Merge, Folded] {
                let w = ws.clone();
                let base = empty.clone();
                let (graph, check_ms) = cx
                    .background_spawn(async move {
                        let g = shape.setup(&w, base, count)?;
                        let start = Instant::now();
                        let plan = w
                            .inspect_workflow(&g)
                            .map_err(|e| anyhow::anyhow!("{shape:?} {count}: {}", e.message))?;
                        ensure!(plan.levels.iter().map(Vec::len).sum::<usize>() == count);
                        Ok::<_, anyhow::Error>((g, start.elapsed().as_secs_f64() * 1000.))
                    })
                    .await?;
                for (layout, size) in [("desktop", (1280., 800.)), ("compact", (724., 501.))] {
                    capture::resize(self.h, size, cx).await?;
                    self.update(cx, |s, w, cx| {
                        s.graph.load(Some(&graph), true);
                        s.graph.tree_hidden = false;
                        s.graph.map_hidden = false;
                        w.focus(&s.focus, cx);
                        cx.notify();
                    })?;
                    self.ready(cx).await?;
                    if self.visible_target("coach-panel", 0, cx).is_ok() {
                        self.coach_card_button("coach-hide", cx)?;
                        self.ready(cx).await?;
                        self.coach_collapsed(cx)?;
                    }
                    if count == 600 || (count == 35 && matches!(shape, Fan | Folded)) {
                        self.frame(&format!("{layout}-{shape:?}-{count}"), cx)
                            .await?;
                    }
                    let (at, a, b) = self.update(cx, |s, _, _| s.graph.probe_points())?;
                    if matches!(shape, Folded) {
                        for (card, position) in [(1, a.1), (2, b.1)] {
                            let bounds = self.visible_target(
                                &format!("component-card-component-{card}"),
                                0,
                                cx,
                            )?;
                            ensure!(
                                bounds.contains(&position),
                                "{layout}-{shape:?}-{count} card {card} {position:?} outside {bounds:?}"
                            );
                        }
                    }
                    let mut write =
                        |action: &str, i: usize, (dispatch, frame): (f64, f64)| -> Result<()> {
                            if i >= WARM {
                                csv.serialize((
                                    layout,
                                    format!("{shape:?}"),
                                    count,
                                    action,
                                    i - WARM + 1,
                                    dispatch,
                                    frame,
                                    check_ms,
                                ))?;
                            }
                            Ok(())
                        };
                    self.event_frame(&[(Pointer::Move, at), (Pointer::Down, at)], cx)?;
                    for i in 0..WARM + DRAWS {
                        let shift = if i % 2 == 0 { 8. } else { 0. };
                        let p = at + point(px(shift), px(0.));
                        write("pan", i, self.event_frame(&[(Pointer::Drag, p)], cx)?)?;
                        let x = self.update(cx, |s, _, _| s.graph.probe_points().1.1.x)?;
                        ensure!(
                            (f32::from(x - a.1.x) - shift).abs() < 0.1,
                            "{layout}-{shape:?}-{count} #{i}: pan {at:?} did not move by {shift} on {a:?}, found x={x:?}"
                        );
                    }
                    self.event_frame(&[(Pointer::Up, at)], cx)?;
                    for i in 0..WARM + DRAWS {
                        let (id, p) = if i % 2 == 0 { &b } else { &a };
                        write(
                            "select",
                            i,
                            self.event_frame(
                                &[(Pointer::Move, *p), (Pointer::Down, *p), (Pointer::Up, *p)],
                                cx,
                            )?,
                        )?;
                        ensure!(
                            self.update(cx, |s, _, _| s.graph.selected == *id && !s.graph.dirty)?,
                            "{layout}-{shape:?}-{count}: selection at {p:?} did not reach {id}"
                        );
                    }
                    csv.flush()?;
                    self.ready(cx).await?;
                }
            }
        }
        Ok(())
    }
}
