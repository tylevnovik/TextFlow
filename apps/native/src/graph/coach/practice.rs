//! Single steps for the assistant. Read the live draft each time so manual
//! additions, undo and changes to the selected workflow are all respected.
use super::{
    COURSES, Course, Link, Step, Studio, Workflow, Workspace, editable, example_graph, unique,
};
use crate::{Context, Window};
use anyhow::{Context as _, Result, ensure};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Connection {
    pub from: String,
    pub to: String,
    pub source: String,
    pub target: String,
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

fn describe(flow: &Workflow, (from, _, to, _): Link<'_>) -> Result<Connection> {
    let a = flow.node(from).context("找不到连线起点")?;
    let b = flow.node(to).context("找不到连线终点")?;
    Ok(Connection {
        from: from.to_owned(),
        to: to.to_owned(),
        source: a.label.clone(),
        target: b.label.clone(),
    })
}

pub(crate) fn next_link(s: &Studio, course: usize) -> Result<Option<Connection>> {
    let flow = &s.graph.draft;
    first_link(checked(s, course)?, flow, &s.ws)?
        .map(|link| describe(flow, link))
        .transpose()
}

// The ordinary form owns these identifiers until it is submitted or closed.
// A display label is never used as a node or port identifier.
pub(in crate::graph) struct LinkPreset {
    course: usize,
    project: String,
    workflow: String,
    from: String,
    output: String,
    to: String,
    input: String,
}

impl LinkPreset {
    fn new(
        course: usize,
        project: &str,
        workflow: &str,
        (from, output, to, input): Link<'_>,
    ) -> Self {
        Self {
            course,
            project: project.to_owned(),
            workflow: workflow.to_owned(),
            from: from.to_owned(),
            output: output.to_owned(),
            to: to.to_owned(),
            input: input.to_owned(),
        }
    }

    pub(in crate::graph) fn matches(&self, pair: (&str, &str, &str, &str)) -> bool {
        pair == (
            self.from.as_str(),
            self.output.as_str(),
            self.to.as_str(),
            self.input.as_str(),
        )
    }

    pub(in crate::graph) fn validate(&self, s: &Studio) -> Result<()> {
        ensure!(
            s.pid() == self.project && s.graph.draft.workflow_id == self.workflow,
            "项目或工作流已经切换，请重新选择连线"
        );
        let next = first_link(checked(s, self.course)?, &s.graph.draft, &s.ws)?;
        ensure!(
            next.is_some_and(|pair| self.matches(pair)),
            "待连接的端口已变化，请重新选择连线"
        );
        Ok(())
    }
}

pub(crate) fn open_link(
    s: &mut Studio,
    course: usize,
    w: &mut Window,
    cx: &mut Context<Studio>,
) -> Result<()> {
    editable(s)?;
    ensure!(
        s.editor.is_none() && !s.confirm.active(),
        "请先完成当前窗口的操作"
    );
    let flow = &s.graph.draft;
    let link = first_link(checked(s, course)?, flow, &s.ws)?.context("本课需要的连线已经接好")?;
    let preset = LinkPreset::new(course, s.pid(), &flow.workflow_id, link);
    s.graph.traced_from = None;
    s.graph.center(&preset.from);
    s.link_node_dialog(Some(preset), w, cx)
}

#[cfg(test)]
mod tests {
    use super::*;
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
            for (index, (a, b)) in expected.enumerate() {
                c.check_path(&flow, &ws, "practice")?;
                assert_eq!(ordinal(c, &flow, &ws, Step::Wire), Some((index + 1, total)));
                let link = first_link(c, &flow, &ws)?.unwrap();
                let description = describe(&flow, link)?;
                assert_eq!(flow.node(&description.from).unwrap().node_type, a);
                assert_eq!(flow.node(&description.to).unwrap().node_type, b);
                assert_eq!(first_link(c, &flow, &ws)?, Some(link));
                flow = super::super::linked(&flow, &ws, &[link])?;
            }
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
        ws.node_definitions.retain(|d| d.kind != "clean_text");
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
        let preset = LinkPreset::new(2, "demo", "practice", link);
        assert!(preset.matches(link));
        assert!(!preset.matches((to, out, from, input)));
        assert!(!preset.matches((from, "wrong", to, input)));
        assert!(!preset.matches((from, out, to, "wrong")));
        let updated = super::super::linked(&flow, &ws, &[link])?;
        assert!(!preset.matches(first_link(c, &updated, &ws)?.unwrap()));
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
