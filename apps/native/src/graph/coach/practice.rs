//! Single steps for the assistant. Read the live draft each time so manual
//! additions, undo and changes to the selected workflow are all respected.
use super::super::{
    Graph, MAP_H, MAP_W, Position, ROW, WIDTH, commands::link_choices, labels, ports,
};
use super::{COURSES, Course, Link, Step, Studio, Workflow, Workspace, example_graph, unique};
use anyhow::{Context as _, Result, ensure};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Connection {
    pub from: String,
    pub to: String,
    pub source: String,
    pub target: String,
    pub output: String,
    pub input: String,
}

pub(crate) enum PortStep {
    Reveal {
        output: bool,
    },
    Click {
        output: bool,
        caption: String,
        started: bool,
    },
}

impl Connection {
    // Read the same camera, projected rows and port identifiers as the editor.
    // A clipped endpoint needs locating via the ordinary node list first.
    pub(crate) fn port_step(&self, graph: &Graph) -> Result<PortStep> {
        let output = match &graph.wire {
            None => true,
            Some(w) if w.start.output && w.start.node == self.from && w.start.id == self.output => {
                false
            }
            Some(w) if !w.start.output && w.start.node == self.to && w.start.id == self.input => {
                true
            }
            Some(_) => anyhow::bail!(
                "已选了另一处端口。按 Esc 取消这次连线，再接「{}」和「{}」。",
                self.source,
                self.target
            ),
        };
        let (id, key) = if output {
            (&self.from, &self.output)
        } else {
            (&self.to, &self.input)
        };
        let node = graph
            .draft
            .node(id)
            .context("节点已变化，请核对当前工作流。")?;
        let port = ports::side(node, output)
            .iter()
            .find(|p| p.port_id == *key)
            .context("端口已变化，请核对当前工作流。")?;
        if let Some(wire) = &graph.wire {
            ensure!(
                wire.targets.get(&ports::Socket::new(node, port, output)) == Some(&false),
                "这个端口目前无法直连。按 Esc 取消，再检查输入是否已占用。"
            );
        }
        let camera = graph.camera;
        let (left, top) = camera.project(Position {
            x: graph.axis.map(node.position.x),
            y: graph.visual_y(node),
        });
        let z = camera.z;
        let (x, y) = (
            left + if output { WIDTH * z } else { 0. },
            top + ports::anchor(node, output, key).context("找不到连线端口。")? * z,
        );
        let half_row = ROW * z * 0.5;
        let (right, bottom) = graph.map_offset();
        let map_left = graph.width - right - MAP_W;
        let map_top = graph.height - bottom - MAP_H;
        let under_map = !graph.map_hidden
            && y + half_row >= map_top
            && y - half_row <= map_top + MAP_H
            && left + WIDTH * z + 10. * z >= map_left
            && left - 10. * z <= map_left + MAP_W;
        if z < labels::COMPACT_ZOOM
            || x < 10. * z
            || x > graph.width - 10. * z
            || y - half_row < 42.
            || y + half_row > graph.height - 42.
            || under_map
        {
            ensure!(
                graph.traced_from.is_none(),
                "按 Esc 退出路径高亮，再从节点列表定位端口。"
            );
            let centered = (left + WIDTH * z * 0.5 - graph.width * 0.5).abs() < 1.
                && (top + super::super::node_height(node) * z * 0.5 - graph.center_y()).abs() < 1.;
            ensure!(
                !centered || z < labels::COMPACT_ZOOM,
                "端口被遮住了。可拖动画布，或在工具栏点「切换小地图」收起小地图。"
            );
            return Ok(PortStep::Reveal { output });
        }
        Ok(PortStep::Click {
            output,
            caption: Graph::socket_caption(ports::title(port)).into(),
            started: graph.wire.is_some(),
        })
    }
}

pub(crate) fn trial(
    course: usize,
) -> Option<(&'static str, &'static str, &'static str, &'static str, u64)> {
    let c = COURSES.get(course)?;
    Some((c.tune, c.parameter, c.node_label, c.param_label, c.trial))
}

// The assistant checks its bookmarked workflow before dispatch. Independently
// verify the active saved flow and draft before locating any of their objects.
fn checked(s: &Studio, course: usize) -> Result<&'static Course> {
    let c = COURSES.get(course).context("请选择有效练习")?;
    example_graph(s, course, &s.graph.draft.workflow_id)?;
    Ok(c)
}

fn first_node(
    c: &Course,
    flow: &Workflow,
    ws: &Workspace,
    step: Step,
) -> Result<Option<&'static str>> {
    let previous = match step {
        Step::Sources => None,
        Step::Prepare => Some(Step::Sources),
        Step::Analyze => Some(Step::Prepare),
        _ => return Ok(None),
    };
    if let Some(previous) = previous {
        ensure!(c.complete(flow, ws, previous)?, "请先补齐上一步的节点");
    }
    for &kind in c.group(step) {
        if unique(flow, kind)?.is_none() {
            ws.definition(kind).context("节点库缺少本步需要的节点")?;
            return Ok(Some(kind));
        }
    }
    Ok(None)
}

pub(crate) fn next_node(s: &Studio, course: usize, step: Step) -> Result<Option<&'static str>> {
    first_node(checked(s, course)?, &s.graph.draft, &s.ws, step)
}

// Count completed objects, not clicks. A pre-existing item, a missing middle
// connection and an open (uncommitted) dialog must all give the right ordinal.
fn ordinal(c: &Course, flow: &Workflow, ws: &Workspace, step: Step) -> Option<(usize, usize)> {
    let (total, remaining) = if step == Step::Wire {
        (c.pairs().count(), c.missing(flow, ws).ok()?.len())
    } else {
        let kinds = c.group(step);
        let mut missing = 0;
        for &kind in kinds {
            if unique(flow, kind).ok()?.is_none() {
                missing += 1;
            }
        }
        (kinds.len(), missing)
    };
    (remaining > 0).then(|| (total - remaining + 1, total))
}

pub(crate) fn progress(s: &Studio, course: usize, step: Step) -> Option<(usize, usize)> {
    ordinal(COURSES.get(course)?, &s.graph.draft, &s.ws, step)
}

fn first_link<'a>(c: &Course, flow: &'a Workflow, ws: &Workspace) -> Result<Option<Link<'a>>> {
    Ok(c.missing(flow, ws)?.into_iter().next())
}

// Respect an in-progress connection on any unfinished branch. A selection
// alone does not begin a connection, except in the native connection picker.
fn active_link<'a>(
    c: &Course,
    graph: &'a Graph,
    ws: &Workspace,
    picker: bool,
) -> Result<Option<Link<'a>>> {
    let start = graph.wire.as_ref().map(|w| &w.start);
    if !picker && start.is_none() {
        return first_link(c, &graph.draft, ws);
    }
    let missing = c.missing(&graph.draft, ws)?;
    let chosen = missing.iter().copied().find(|&(from, out, to, input)| {
        if picker {
            graph.selected == from
        } else {
            start.is_some_and(|pin| {
                if pin.output {
                    pin.node == from && pin.id == out
                } else {
                    pin.node == to && pin.id == input
                }
            })
        }
    });
    Ok(chosen.or_else(|| missing.first().copied()))
}

fn describe(flow: &Workflow, (from, output, to, input): Link<'_>) -> Result<Connection> {
    let a = flow.node(from).context("找不到连线起点")?;
    let b = flow.node(to).context("找不到连线终点")?;
    Ok(Connection {
        from: from.to_owned(),
        to: to.to_owned(),
        source: a.label.clone(),
        target: b.label.clone(),
        output: output.to_owned(),
        input: input.to_owned(),
    })
}

pub(crate) fn next_link(s: &Studio, course: usize) -> Result<Option<Connection>> {
    active_link(checked(s, course)?, &s.graph, &s.ws, s.editor.is_some())?
        .map(|link| describe(&s.graph.draft, link))
        .transpose()
}

// The regular connection picker is unfiltered. Identify the desired entry by
// both node and port IDs, even when several visible names are identical.
fn candidate_value(
    flow: &Workflow,
    ws: &Workspace,
    selected: &str,
    wanted: Link<'_>,
) -> Result<String> {
    ensure!(selected == wanted.0, "请先在左侧列表选中连线起点");
    let n = flow.node(selected).context("找不到连线起点")?;
    let choices = link_choices(flow, ws, n);
    let mut matches = choices
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.endpoints() == wanted);
    let (index, _) = matches.next().context("请检查目标端口是否已被占用")?;
    ensure!(matches.next().is_none(), "连线端口重复，请检查节点");
    Ok(index.to_string())
}

pub(crate) fn pair_value(s: &Studio, course: usize) -> Result<String> {
    let flow = &s.graph.draft;
    let link = active_link(checked(s, course)?, &s.graph, &s.ws, true)?
        .context("本课需要的连线已经接好")?;
    candidate_value(flow, &s.ws, &s.graph.selected, link)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{forms::Kind, graph::commands::link_picker};
    use serde_json::{Value, json};

    fn workspace() -> Result<Workspace> {
        let mut catalog: Value =
            serde_json::from_str(include_str!("../../../../../resources/native-catalog.json"))?;
        Ok(Workspace {
            node_definitions: serde_json::from_value(catalog["node_definitions"].take())?,
            port_compatibility: serde_json::from_value(catalog["port_compatibility"].take())?,
            ..Default::default()
        })
    }

    fn blank() -> Result<Workflow> {
        let mut flow = Workflow {
            workflow_id: "practice".into(),
            ..Default::default()
        };
        flow.mark_native()?;
        Ok(flow)
    }

    fn add(flow: &mut Workflow, ws: &Workspace, kind: &str) {
        flow.add_for_corpus(ws.definition(kind).unwrap(), Default::default(), &ws.corpus);
    }

    #[test]
    fn ports_follow_the_actual_gesture_in_either_direction_and_do_not_edit_the_draft() -> Result<()>
    {
        let ws = workspace()?;
        let course = &COURSES[0];
        let mut draft = blank()?;
        for step in [Step::Sources, Step::Prepare, Step::Analyze] {
            for &kind in course.group(step) {
                add(&mut draft, &ws, kind);
            }
        }
        let edge = describe(&draft, first_link(course, &draft, &ws)?.unwrap())?;
        let source = ports::Socket {
            node: edge.from.clone(),
            id: edge.output.clone(),
            output: true,
        };
        let destination = ports::Socket {
            node: edge.to.clone(),
            id: edge.input.clone(),
            output: false,
        };
        let mut graph = Graph {
            draft: draft.clone(),
            width: 416.,
            height: 355.,
            ..Default::default()
        };
        graph.refresh_projection();
        assert!(matches!(
            edge.port_step(&graph)?,
            PortStep::Reveal { output: true }
        ));
        graph.center(&edge.from);
        assert!(matches!(
            edge.port_step(&graph)?,
            PortStep::Click {
                output: true,
                started: false,
                ..
            }
        ));
        for (start, target) in [(&source, &destination), (&destination, &source)] {
            graph.wire = Some(ports::Wire {
                start: start.clone(),
                cursor: Default::default(),
                targets: [(target.clone(), false)].into(),
            });
            graph.center(&target.node);
            assert!(
                matches!(edge.port_step(&graph)?, PortStep::Click { output, started: true, .. } if output == target.output)
            );
            graph.camera.y -= 500.;
            assert!(
                matches!(edge.port_step(&graph)?, PortStep::Reveal { output } if output == target.output)
            );
            graph.wire.as_mut().unwrap().targets.clear();
            assert!(edge.port_step(&graph).is_err());
            graph.wire.as_mut().unwrap().start.id = "different".into();
            assert!(
                edge.port_step(&graph)
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("Esc")
            );
        }
        graph.cancel_gesture();
        graph.center(&edge.from);
        graph.camera.z = 0.5;
        assert!(matches!(
            edge.port_step(&graph)?,
            PortStep::Reveal { output: true }
        ));
        graph.center(&edge.from);
        assert!(matches!(
            edge.port_step(&graph)?,
            PortStep::Click {
                output: true,
                started: false,
                ..
            }
        ));
        assert_eq!(graph.draft, draft);
        let later = *course.missing(&draft, &ws)?.last().unwrap();
        let (from, out, to, input) = later;
        graph.selected = from.to_owned();
        assert_eq!(
            active_link(course, &graph, &ws, false)?,
            first_link(course, &draft, &ws)?
        );
        assert_eq!(active_link(course, &graph, &ws, true)?, Some(later));
        for (node, id, output) in [(from, out, true), (to, input, false)] {
            graph.wire = Some(ports::Wire {
                start: ports::Socket {
                    node: node.into(),
                    id: id.into(),
                    output,
                },
                cursor: Default::default(),
                targets: Default::default(),
            });
            assert_eq!(active_link(course, &graph, &ws, false)?, Some(later));
        }
        graph.cancel_gesture();
        assert_eq!(
            active_link(course, &graph, &ws, false)?,
            first_link(course, &draft, &ws)?
        );
        Ok(())
    }

    #[test]
    fn three_courses_offer_one_real_node_and_port_pair_at_a_time() -> Result<()> {
        let ws = workspace()?;
        let analyses: &[&[&str]] = &[
            &["frequency_statistics", "save_csv"],
            &["cooccurrence_analysis", "save_csv"],
            &[
                "keyword_extraction",
                "institution_keyword_analysis",
                "save_csv",
            ],
        ];
        let sources: &[&str] = &["corpus_input", "dictionary_input"];
        let prepare: &[&str] = &[
            "clean_text",
            "normalize_text",
            "tokenize",
            "apply_dictionary_rules",
            "filter_terms",
        ];
        for (i, c) in COURSES.iter().enumerate() {
            let mut flow = blank()?;
            assert!(first_node(c, &flow, &ws, Step::Prepare).is_err());
            assert!(first_node(c, &flow, &ws, Step::Analyze).is_err());
            assert!(first_link(c, &flow, &ws).is_err());
            for (step, kinds) in [
                (Step::Sources, sources),
                (Step::Prepare, prepare),
                (Step::Analyze, analyses[i]),
            ] {
                for (index, &kind) in kinds.iter().enumerate() {
                    c.check_path(&flow, &ws, "practice")?;
                    let before = flow.clone();
                    assert_eq!(first_node(c, &flow, &ws, step)?, Some(kind));
                    assert_eq!(ordinal(c, &flow, &ws, step), Some((index + 1, kinds.len())));
                    assert_eq!(flow, before);
                    add(&mut flow, &ws, kind);
                }
                assert_eq!(first_node(c, &flow, &ws, step)?, None);
                assert_eq!(ordinal(c, &flow, &ws, step), None);
                assert!(c.complete(&flow, &ws, step)?);
            }
            let mut path = vec!["corpus_input"];
            path.extend_from_slice(prepare);
            path.extend_from_slice(analyses[i]);
            let expected = path
                .windows(2)
                .map(|pair| (pair[0], pair[1]))
                .chain([("dictionary_input", "apply_dictionary_rules")]);
            let total = path.len();
            let mut decisions = 0;
            for (index, (a, b)) in expected.enumerate() {
                c.check_path(&flow, &ws, "practice")?;
                assert_eq!(ordinal(c, &flow, &ws, Step::Wire), Some((index + 1, total)));
                let link = first_link(c, &flow, &ws)?.unwrap();
                let description = describe(&flow, link)?;
                assert_eq!(flow.node(&description.from).unwrap().node_type, a);
                assert_eq!(flow.node(&description.to).unwrap().node_type, b);
                let choices = link_choices(&flow, &ws, flow.node(link.0).unwrap());
                let index = candidate_value(&flow, &ws, link.0, link)?.parse::<usize>()?;
                assert_eq!(choices[index].endpoints(), link);
                let picker = link_picker(&choices);
                let Kind::Pick(options) = picker.kind else {
                    anyhow::bail!("expected a port picker")
                };
                assert_eq!(options.len(), choices.len());
                assert_eq!(options[index].0, index.to_string());
                assert_eq!(options[index].1, choices[index].label);
                assert!(picker.required);
                assert_eq!(picker.value, if choices.len() == 1 { "0" } else { "" });
                if choices.len() > 1 {
                    decisions += 1;
                }
                assert_eq!(first_link(c, &flow, &ws)?, Some(link));
                flow = super::super::linked(&flow, &ws, &[link])?;
            }
            assert!(decisions > 0 && decisions < total);
            assert_eq!(first_link(c, &flow, &ws)?, None);
            assert_eq!(ordinal(c, &flow, &ws, Step::Wire), None);
            assert!(c.complete(&flow, &ws, Step::Wire)?);
            let removed = flow.edges.remove(2);
            assert_eq!(ordinal(c, &flow, &ws, Step::Wire), Some((total, total)));
            assert_eq!(
                first_link(c, &flow, &ws)?,
                Some(super::super::edge_link(&removed))
            );
        }
        Ok(())
    }

    #[test]
    fn partial_and_invalid_drafts_never_offer_a_duplicate_or_an_unavailable_node() -> Result<()> {
        let c = &COURSES[0];
        let mut ws = workspace()?;
        let mut flow = blank()?;
        add(&mut flow, &ws, "dictionary_input");
        assert_eq!(ordinal(c, &flow, &ws, Step::Sources), Some((2, 2)));
        assert_eq!(
            first_node(c, &flow, &ws, Step::Sources)?,
            Some("corpus_input")
        );
        add(&mut flow, &ws, "corpus_input");
        assert!(first_node(c, &flow, &ws, Step::Analyze).is_err());
        for step in [Step::Wire, Step::Arrange, Step::Tune] {
            assert_eq!(first_node(c, &flow, &ws, step)?, None);
        }
        let mut disabled = flow.clone();
        disabled.nodes[0].ui_state = json!({"bypassed":true});
        assert!(first_node(c, &disabled, &ws, Step::Sources).is_err());
        let mut duplicate = flow.clone();
        add(&mut duplicate, &ws, "dictionary_input");
        assert!(first_node(c, &duplicate, &ws, Step::Sources).is_err());
        assert!(c.check_path(&duplicate, &ws, "practice").is_err());
        ws.node_definitions
            .to_mut()
            .retain(|d| d.kind != "clean_text");
        assert!(first_node(c, &flow, &ws, Step::Prepare).is_err());
        Ok(())
    }

    #[test]
    fn identical_display_names_never_allow_a_different_endpoint() -> Result<()> {
        let c = &COURSES[2];
        let ws = workspace()?;
        let mut flow = blank()?;
        for step in [Step::Sources, Step::Prepare, Step::Analyze] {
            for &kind in c.group(step) {
                add(&mut flow, &ws, kind);
            }
        }
        for node in &mut flow.nodes {
            node.label = "同名节点".into();
        }
        let link = first_link(c, &flow, &ws)?.unwrap();
        let (from, out, to, input) = link;
        let visible = describe(&flow, link)?;
        assert_eq!(visible.source, "同名节点");
        assert_eq!(visible.target, "同名节点");
        assert_ne!(visible.from, visible.to);
        // Give the ordinary picker an earlier, equally compatible target with
        // the very same display name, and verify it isn't silently selected.
        let mut ambiguous = flow.clone();
        let mut extra = flow.node(to).unwrap().clone();
        extra.node_id = "competing".into();
        ambiguous.nodes.insert(0, extra);
        let choices = link_choices(&ambiguous, &ws, ambiguous.node(from).unwrap());
        assert!(choices.len() > 1);
        assert!(link_picker(&choices).value.is_empty());
        let index = candidate_value(&ambiguous, &ws, from, link)?.parse::<usize>()?;
        assert!(index > 0);
        assert_eq!(choices[index].endpoints(), link);
        assert_ne!(choices[0].label, choices[index].label);
        assert!(candidate_value(&flow, &ws, to, link).is_err());
        assert!(candidate_value(&flow, &ws, from, (from, "wrong", to, input)).is_err());
        assert!(candidate_value(&flow, &ws, from, (from, out, to, "wrong")).is_err());
        let updated = super::super::linked(&flow, &ws, &[link])?;
        assert!(candidate_value(&updated, &ws, from, link).is_err());
        Ok(())
    }

    #[test]
    fn trials_match_the_real_parameter_and_course_values() -> Result<()> {
        let ws = workspace()?;
        for (i, (kind, key, value)) in [
            ("filter_terms", "min_term_frequency", 3),
            ("cooccurrence_analysis", "cooccurrence_window", 2),
            ("keyword_extraction", "top_k_per_doc", 3),
        ]
        .into_iter()
        .enumerate()
        {
            let def = ws.definition(kind).unwrap();
            let param = def.parameter(key).unwrap();
            assert_eq!(
                trial(i),
                Some((kind, key, def.title.as_str(), param.label.as_str(), value))
            );
        }
        assert!(trial(COURSES.len()).is_none());
        assert!(trial(usize::MAX).is_none());
        Ok(())
    }
}
