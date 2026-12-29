use super::*;
use model::Summary;

pub(super) fn matches(pr: &Summary, q: &str) -> bool {
    q.is_empty() || pr.name.to_lowercase().contains(q) || pr.description.to_lowercase().contains(q)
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
            return projects
                .iter()
                .position(|pr| pr.id == current)
                .or_else(|| projects.iter().position(|pr| matches(pr, q)));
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
    } else if target == "open-project" && !q.is_empty() && !projects.is_empty() {
        return "project-search";
    }
    target
}

impl Studio {
    pub(crate) fn project_search_missed(&self) -> bool {
        let q = self.query.trim().to_lowercase();
        !q.is_empty()
            && !self.ws.recent_projects.is_empty()
            && !self.ws.recent_projects.iter().any(|p| matches(p, &q))
    }

    pub(crate) fn project_guide_target(&self, target: &'static str) -> &'static str {
        visible_target(
            &self.ws.recent_projects,
            self.pid(),
            &self.query.trim().to_lowercase(),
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
    fn open_targets_follow_identity_in_one_searchable_list() {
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
            assert_eq!(visible_target(&projects, "", "", target), target);
            assert_eq!(
                visible_target(&projects, "", "个人", target),
                "project-search"
            );
        }
        assert_eq!(
            open_index(&projects, "当前项目", "", "open-project"),
            Some(4)
        );
        assert_eq!(open_index(&projects, "", "", "open-project"), Some(0));
        assert_eq!(open_index(&projects, "", "当前", "open-project"), Some(4));
        assert_eq!(
            visible_target(&projects, "", "无匹配", "open-project"),
            "project-search"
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
            assert_eq!(visible_target(&projects, id, "", target), target);
            assert_eq!(
                visible_target(&projects, id, "个人", target),
                "project-search"
            );
            assert_eq!(visible_target(&projects, "个人", "", target), target);
        }
    }

    #[test]
    fn project_search_uses_only_the_saved_name_and_description() {
        let mut sample = project("project-1e552b90d841");
        assert!(!super::matches(&sample, "模拟数据"));
        sample.description = "教学模拟数据，由 TextFlow 生成。".into();
        assert!(super::matches(&sample, "模拟数据"));
        let mut regular = project("我的论文");
        regular.description = "分析 WoS 文献".into();
        assert!(super::matches(&regular, "wos"));
        assert!(!super::matches(&regular, "模拟数据"));
        regular.description = "大家在谈论哪些出行问题？ 练习使用模拟数据，可以自由修改。".into();
        assert!(super::matches(&regular, "模拟数据"));
        assert!(super::matches(&regular, "练习"));
        assert!(super::matches(&regular, "出行问题"));
    }
}
