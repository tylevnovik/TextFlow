use super::*;
use model::Summary;

pub(super) fn matches(pr: &Summary, q: &str) -> bool {
    q.is_empty()
        || pr.name.to_lowercase().contains(q)
        || overview::project_notes(&pr.description)
            .to_lowercase()
            .contains(q)
        || (overview::SAMPLE_SOURCE.contains(q) && tutorial::summary(pr).is_some())
}

pub(super) fn grouped(projects: &[Summary], q: &str) -> bool {
    q.is_empty() && projects.iter().any(|pr| tutorial::summary(pr).is_none())
}

// The action and its highlight must pick the same bundled identity even when
// recent projects are reordered. Only the generic Open task has a fallback.
pub(super) fn open_index(
    projects: &[Summary],
    current: &str,
    q: &str,
    target: &str,
) -> Option<usize> {
    let number = match target {
        "tutorial-open-1" => 1,
        "tutorial-open-2" => 2,
        "tutorial-open-3" => 3,
        "open-project" => {
            return projects.iter().position(|pr| pr.id == current).or_else(|| {
                if grouped(projects, q) {
                    projects
                        .iter()
                        .position(|pr| tutorial::summary(pr).is_none())
                } else {
                    projects.iter().position(|pr| matches(pr, q))
                }
            });
        }
        _ => return None,
    };
    projects
        .iter()
        .position(|pr| tutorial::summary(pr).is_some_and(|lesson| lesson.number == number))
}

fn visible_target(
    projects: &[Summary],
    current: &str,
    q: &str,
    expanded: bool,
    target: &'static str,
) -> &'static str {
    let index = match target {
        "open-path" | "copy-project" | "project-template" | "backup" | "remove" => {
            projects.iter().position(|pr| pr.id == current)
        }
        _ => open_index(projects, current, q, target),
    };
    if let Some(i) = index {
        if !matches(&projects[i], q) {
            return "project-search";
        }
        if !expanded && tutorial::summary(&projects[i]).is_some() && grouped(projects, q) {
            return "reference-projects";
        }
    } else if target == "open-project" && !q.is_empty() && !projects.is_empty() {
        return "project-search";
    }
    target
}

impl Studio {
    pub(super) fn reference_projects_open(&self) -> bool {
        self.coach
            .references_expanded
            .unwrap_or_else(|| self.teaching_project())
    }

    pub(crate) fn project_guide_target(&self, target: &'static str) -> &'static str {
        visible_target(
            &self.ws.recent_projects,
            self.pid(),
            &self.query.trim().to_lowercase(),
            self.reference_projects_open(),
            target,
        )
    }

    // Retain the indexed GPUI id and tooltip of each card's actual button.
    pub(super) fn guide_project_action(
        &self,
        button: Stateful<Div>,
        target: Option<&str>,
        p: Palette,
    ) -> AnyElement {
        if let Some(id) = target
            && let Some(ElementId::NamedInteger(name, _)) = Element::id(&button)
            && name.as_str() == id
        {
            self.coach_frame(id, div().flex_shrink_0().child(button), p)
                .into_any_element()
        } else {
            button.into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Summary, open_index, visible_target};

    fn project(id: &str) -> Summary {
        Summary {
            id: id.to_owned(),
            name: id.to_owned(),
            description: String::new(),
            path: Default::default(),
            updated_at: String::new(),
            document_count: 0,
            run_count: 0,
        }
    }

    #[test]
    fn open_targets_follow_identity_and_disclosure_visibility() {
        let projects = [
            "project-2f274eb1bc08",
            "示例 01 - 个人论文",
            "project-0c3ee4912280",
            "project-1e552b90d841",
            "当前项目",
        ]
        .map(project);
        for (target, i) in [
            ("tutorial-open-1", 3),
            ("tutorial-open-2", 2),
            ("tutorial-open-3", 0),
        ] {
            assert_eq!(open_index(&projects, "当前项目", "", target), Some(i));
            assert_eq!(
                visible_target(&projects, "", "", false, target),
                "reference-projects"
            );
            assert_eq!(visible_target(&projects, "", "", true, target), target);
            assert_eq!(
                visible_target(&projects, "", "个人", true, target),
                "project-search"
            );
        }
        assert_eq!(
            open_index(&projects, "当前项目", "", "open-project"),
            Some(4)
        );
        assert_eq!(open_index(&projects, "", "", "open-project"), Some(1));
        assert_eq!(open_index(&projects, "", "当前", "open-project"), Some(4));
        assert_eq!(
            visible_target(&projects[2..4], "", "", false, "tutorial-open-2"),
            "tutorial-open-2"
        );
    }

    #[test]
    fn current_project_actions_never_fall_back_to_another_card() {
        let id = "project-0c3ee4912280";
        let projects = ["个人", id].map(project);
        for target in [
            "open-path",
            "copy-project",
            "project-template",
            "backup",
            "remove",
        ] {
            assert_eq!(open_index(&projects, id, "", target), None);
            assert_eq!(
                visible_target(&projects, id, "", false, target),
                "reference-projects"
            );
            assert_eq!(
                visible_target(&projects, id, "个人", true, target),
                "project-search"
            );
            assert_eq!(visible_target(&projects, "个人", "", false, target), target);
        }
    }

    #[test]
    fn project_search_uses_project_metadata_without_injected_questions() {
        let sample = project("project-1e552b90d841");
        assert!(super::matches(&sample, "模拟数据"));
        assert!(!super::matches(&sample, "哪些高频词"));
        let mut regular = project("我的论文");
        regular.description = "分析 WoS 文献".into();
        assert!(super::matches(&regular, "wos"));
        assert!(!super::matches(&regular, "模拟数据"));
        regular.description = "大家在谈论哪些出行问题？ 练习使用模拟数据，可以自由修改。".into();
        assert!(super::matches(&regular, "模拟数据"));
        assert!(!super::matches(&regular, "练习"));
    }
}
