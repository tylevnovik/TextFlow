//! Reproduce the clicks in another blank project with the assistant disabled.
//! Only target names and typed text cross the boundary. Re-measure the live
//! positions and send wheel, mouse and keyboard events for each new window.
use super::*;

pub(super) struct Gesture {
    step: usize,
    target: Subject,
    value: Option<String>,
}

impl Walk<'_> {
    pub(super) fn remember(&mut self, target: &Subject, cx: &mut AsyncApp) -> Result<()> {
        let value = match target {
            Subject::Control(id) if id.starts_with("form-input-") => {
                Some(self.host.practice_text(&id["form-input-".len()..], cx)?)
            }
            _ => None,
        };
        self.trace.push(Gesture {
            step: self.step,
            target: target.clone(),
            value,
        });
        Ok(())
    }

    pub(super) fn snapshot(&self, step: usize, cx: &mut AsyncApp) -> Result<Value> {
        self.host.update(cx,|s,_,_|{
            let key=self.lesson.practice().table;
            let flow=&s.graph.draft;
            // Compare the meaningful data, omitting fresh IDs, paths and times.
            let details=match step{
                1|2=>json!([s.import.template,s.import.preview["samples"][0]["examples"]]),
                3=>json!(s.ws.corpus.iter().map(|v|json!([v["doc_id"],v["title"],v["raw_text"],v["year"],v["institution"]])).collect::<Vec<_>>()),
                4|5=>json!([s.dict.kind,rows(&s.dict.loaded["entries"]).iter().map(|v|json!([v["source"],v["enabled"]])).collect::<Vec<_>>()]),
                12|16=>s.project().unwrap().results[key].clone(),
                13=>s.selected().map(|v|v.into_owned()).unwrap_or_default(),
                14=>{
                    let reader = s.analysis.evidence.as_ref().context("no concordance")?;
                    let data = &reader.data;
                    json!([reader.doc, reader.occurrence, data.result_key, data.target,
                        data.occurrences, data.window, data.documents])
                }
                18=>{
                    let report=s.export.as_ref().context("no export receipt")?;
                    super::super::coach::check_export(report)?;
                    let [file] = rows(&report["files"]) else {
                        anyhow::bail!("expected one exported CSV")
                    };
                    let path = std::path::Path::new(field(file, "path"));
                    // Compare all rows of the second run, including the ones
                    // outside the project's small in-memory preview.
                    json!([report["current_table"], report["tables"][0]["rows"],
                        path.file_name().and_then(|n| n.to_str()), fs::read_to_string(path)?])
                }
                _=>Value::Null,
            };
            Ok(json!({
                "documents":s.ws.corpus.len(),"page":s.page.label(),
                "nodes":flow.nodes.iter().map(|n| json!([n.node_type,n.label,n.config])).collect::<Vec<_>>(),
                "edges":flow.edges.iter().map(|e|json!([e.from_node,e.from_port,e.to_node,e.to_port])).collect::<Vec<_>>(),
                "runs":s.project().unwrap().run_history.iter().map(|r|{
                    rows(&r["artifacts"]).iter().filter(|a|a["kind"]=="table").map(|a|json!([a["result_key"],a["row_count"]])).collect::<Vec<_>>()
                }).collect::<Vec<_>>(),"stage_data":details}))
        })?
    }

    pub(super) async fn independent(&self, expected: Vec<Value>, cx: &mut AsyncApp) -> Result<()> {
        let host = self.host;
        // This is the only preferences fixture. No assistant/bookmark exists
        // for the second project and the entire UI is navigated from scratch.
        host.update(cx, |s, _, cx| {
            s.prefs.orb_hidden = true;
            s.recent_folder = Some(s.workspace_dir.clone());
            cx.notify();
        })?;
        host.ready(cx).await?;
        host.plain_press(&Subject::Page(Page::Projects), cx).await?;
        host.plain_press(&control("create"), cx).await?;
        host.plain_press(&control("form-input-name"), cx).await?;
        host.type_value(&format!("自主分析 {}", self.lesson as usize + 1), cx)
            .await?;
        host.plain_press(&control("form-commit"), cx).await?;
        ensure!(
            host.update(cx, |s, _, _| s.pid() != self.project
                && s.ws.corpus.is_empty()
                && s.graph.draft.nodes.is_empty()
                && s.coach.active_course().is_none())?,
            "not a fresh ordinary project"
        );
        let mut report = String::from("step,controls,documents,nodes,edges,runs,identical\n");
        for (i, prior) in expected.into_iter().enumerate() {
            let step = i + 1;
            let mut controls = 0;
            for gesture in self.trace.iter().filter(|g| g.step == step) {
                controls += 1;
                if let Err(e) = host.plain_press(&gesture.target, cx).await {
                    host.frame(&self.lesson.frame("independent-failed"), cx)
                        .await?;
                    return Err(e).with_context(|| {
                        format!("ordinary step {step}.{controls} {:?}", gesture.target)
                    });
                }
                if gesture.target == control("form-select-scope") {
                    host.key("home", cx)?;
                    host.key("down", cx)?;
                    host.key("enter", cx)?;
                    host.ready(cx).await?;
                }
                if let Some(value) = &gesture.value {
                    host.type_value(value, cx).await?
                }
                ensure!(
                    host.update(cx, |s, _, _| !s.practice_visible()
                        && s.prefs.orb_hidden
                        && s.coach.active_course().is_none())?,
                    "the independent project unexpectedly activated the coach"
                );
                if matches!(&gesture.target,Subject::Control(t) if t.starts_with("file-place-"))
                    || gesture.target == control("import-suggest")
                    || (step == 6 && gesture.target == control("add-node") && controls < 4)
                {
                    host.frame(
                        &self.lesson.frame(&format!("independent-{step:02}-dialog")),
                        cx,
                    )
                    .await?;
                }
            }
            let actual = self.snapshot(step, cx)?;
            if prior != actual {
                host.frame(&self.lesson.frame("independent-mismatch"), cx)
                    .await?;
                let keys = prior
                    .as_object()
                    .unwrap()
                    .iter()
                    .filter_map(|(k, v)| (*v != actual[k]).then_some(k.as_str()))
                    .collect::<Vec<_>>();
                anyhow::bail!(
                    "ordinary step {step} differs in {keys:?}, page {}, dialog {:?}",
                    actual["page"],
                    host.update(cx, |s, _, _| s
                        .editor
                        .as_ref()
                        .map(|e| e.form.title.clone()))?
                );
            }
            if matches!(step, 3 | 9 | 13 | 14 | 18) {
                host.frame(&self.lesson.frame(&format!("independent-{step:02}")), cx)
                    .await?;
            }
            report += &format!(
                "{step},{controls},{},{},{},{},true\n",
                actual["documents"],
                rows(&actual["nodes"]).len(),
                rows(&actual["edges"]).len(),
                rows(&actual["runs"]).len()
            );
            fs::write(
                host.output.join(self.lesson.frame("independent.csv")),
                report.as_bytes(),
            )?;
        }
        if self.lesson == Lesson::Batteries {
            host.update(cx, |s, w, cx| {
                s.prefs.orb_hidden = false;
                s.coach_home(w, cx);
            })?;
            host.ready(cx).await?;
        }
        Ok(())
    }
}

impl Host {
    async fn plain_press(&self, target: &Subject, cx: &mut AsyncApp) -> Result<()> {
        let id = match target {
            Subject::Page(p) => format!("plain-page-{}", p.label()),
            Subject::Control(name) if name == "form-commit" => "form-submit".into(),
            Subject::Control(name) => format!("plain-{name}"),
            Subject::Port(id, output, port) => {
                let index = self
                    .update(cx, |s, _, _| {
                        let node = s.graph.draft.node(id)?;
                        let side = if *output { &node.outputs } else { &node.inputs };
                        side.iter().position(|p| p.port_id == *port)
                    })?
                    .context("no matching port in the ordinary graph")?;
                return self
                    .pin(id, if *output { "out" } else { "in" }, index, cx)
                    .await;
            }
            _ => anyhow::bail!("no ordinary equivalent for {target:?}"),
        };
        let virtual_group = [
            "plain-form-option-",
            "plain-result-row-",
            "plain-find-",
            "plain-file-entry-",
        ]
        .into_iter()
        .find(|prefix| id.starts_with(prefix));
        let mut direction = 1.;
        for attempt in 0..80 {
            let (click, position) = cx.update(|cx| {
                self.h.update(cx, |_, w, cx| -> Result<_> {
                    cx.global_mut::<capture::Preview>().rects.clear();
                    w.refresh();
                    w.draw(cx).clear(cx);
                    let rects = &cx.global::<capture::Preview>().rects;
                    ensure!(
                        !rects.contains_key("coach-open") && !rects.contains_key("practice-hit"),
                        "assistant still shown"
                    );
                    let view = Bounds::new(point(px(0.), px(0.)), w.viewport_size());
                    let exact = rects.get(&id);
                    let rect = exact
                        .or_else(|| {
                            let group = virtual_group?;
                            rects
                                .iter()
                                .find(|(key, b)| {
                                    key.starts_with(group)
                                        && b.len() > 1
                                        && b[0].intersect(&b[1]).size.height >= px(12.)
                                })
                                .map(|(_, a)| a)
                        })
                        .with_context(|| format!("no live target or list for {id}"))?;
                    let bounds = rect[0];
                    let clip = rect.get(1).copied().unwrap_or(view).intersect(&view);
                    let visible = bounds.intersect(&clip);
                    if exact.is_some()
                        && visible.size.height >= px(14.)
                        && visible.size.width >= px(12.)
                    {
                        return Ok((true, visible.center()));
                    }
                    let mut wheel_area = clip;
                    if id.starts_with("plain-form-")
                        && let Some(editor) = &self.view.read(cx).editor
                        && (!id.starts_with("plain-form-option-") || clip.size.height < px(12.))
                    {
                        wheel_area = editor.viewport().intersect(&view);
                    }
                    if exact.is_some() {
                        direction = if bounds.center().y < wheel_area.center().y {
                            -1.
                        } else {
                            1.
                        }
                    } else if attempt == 55 {
                        direction = -1.
                    }
                    let mut position = wheel_area.center();
                    // Scroll in the margin so a textarea or embedded popup
                    // cannot capture the form's wheel input.
                    if id.starts_with("plain-form-")
                        && (!id.starts_with("plain-form-option-") || wheel_area != clip)
                    {
                        position.x = wheel_area.left() + px(8.);
                    }
                    Ok((false, position))
                })
            })??;
            cx.update(|cx| {
                self.h.update(cx, |_, w, cx| {
                    capture::Pointer::Move.dispatch(position, w, cx);
                    w.draw(cx).clear(cx);
                    if click {
                        capture::Pointer::Down.dispatch(position, w, cx);
                        w.draw(cx).clear(cx);
                        capture::Pointer::Up.dispatch(position, w, cx);
                    } else {
                        w.dispatch_event(
                            PlatformInput::Scroll(ScrollEvent {
                                position,
                                delta: ScrollDelta::Pixels(point(px(0.), px(-92. * direction))),
                                ..Default::default()
                            }),
                            cx,
                        );
                    }
                    w.draw(cx).clear(cx);
                })
            })?;
            self.ready(cx).await?;
            if click {
                return Ok(());
            }
        }
        anyhow::bail!("could not scroll to {id}")
    }
}
