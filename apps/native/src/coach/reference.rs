//! Reference projects have the same overview as other projects. These five
//! shortcuts and their explanations live only on the assistant's home card.
use super::{orb::Card, tasks::Task, *};
use gpui_liquid_glass::{ActionButton, ButtonStyle};
use overview::tutorial::{self, Lesson, probe};

// Each small text button fits two CJK characters on a 298 px wide card.
const ACTIONS: [(Task, &str, &str); 5] = [
    (Task::ReadTutorial, "tutorial-read", "原文"),
    (Task::Run, "tutorial-run", "运行"),
    (Task::TuneTutorial, "tutorial-parameter", "调参"),
    (Task::LessonResult, "tutorial-results", "结果"),
    (Task::CompareTutorial, "tutorial-compare", "对比"),
];

fn recommendation(dirty: bool, has_run: bool, comparable: bool, tunable: bool) -> Task {
    if dirty {
        Task::Run
    } else if !has_run {
        Task::ReadTutorial
    } else if comparable {
        Task::CompareTutorial
    } else if tunable {
        Task::TuneTutorial
    } else {
        Task::LessonResult
    }
}

impl Studio {
    // Interpretations belong to the orb and expire with this specific editor.
    // Reopening a dialog with identical field labels must not revive a note.
    pub(crate) fn attach_reference_note(&mut self, text: String) -> Option<FocusHandle> {
        let id = self.editor.as_ref()?.identity().clone();
        self.coach.reference_note = Some((id.clone(), text));
        Some(id)
    }

    pub(crate) fn reference_note(&self) -> Option<&str> {
        let (id, text) = self.coach.reference_note.as_ref()?;
        (self.editor.as_ref()?.identity() == id).then_some(text.as_str())
    }

    fn reference_lesson(&self) -> Option<&'static Lesson> {
        if self.page != Page::Overview
            || self.editor.is_some()
            || self.confirm.active()
            || !matches!(self.coach.orb.card.as_ref(), Some(Card::Home))
        {
            return None;
        }
        tutorial::project(self.project()?)
    }

    fn reference_advice(&self) -> Option<(Task, String)> {
        let lesson = self.reference_lesson()?;
        let project = self.project()?;
        if self.ws.corpus.is_empty() {
            return Some((
                Task::ReadTutorial,
                "这个项目还没有文档。导入语料后可读原文并运行工作流。".into(),
            ));
        }
        if self.graph.draft.nodes.is_empty() {
            return Some((
                Task::ReadTutorial,
                "可先读原文。当前画布为空，选择或创建工作流后才能运行。".into(),
            ));
        }
        let action = recommendation(
            self.graph.dirty,
            project.latest().is_some(),
            lesson.can_compare(project),
            lesson.target(self).is_some(),
        );
        let text = match action {
            Task::ReadTutorial => lesson.read_hint(self),
            Task::TuneTutorial => lesson.change_hint(self),
            Task::Run if project.latest().is_none() => "工作流有未保存的修改。点「运行」保存草稿、生成第一份结果，再回到概览调参。".into(),
            Task::Run => "工作流有未保存的修改。点「运行」会先保存草稿。完成后回到概览，在这里对比前后两次结果。".into(),
            Task::CompareTutorial => "点「对比」核对两次的参数、处理篇数和表格行数。先确认两次统计的是同一个词或词对，再比较计数。".into(),
            _ => "可点「结果」查看上次运行的表。当前流程没有唯一可调的目标，请先检查分析节点和上游连接。".into(),
        };
        Some((action, text))
    }

    #[cfg(feature = "capture")]
    pub(crate) fn orb_reference_hint(&self) -> Option<String> {
        self.reference_advice().map(|(_, hint)| hint)
    }

    pub(crate) fn orb_reference(&self, p: Palette, cx: &Context<Self>) -> Option<Div> {
        let (recommended, hint) = self.reference_advice()?;
        let mut actions = row().w_full().justify_between().flex_shrink_0();
        for (task, id, label) in ACTIONS {
            let project = self.pid().to_owned();
            let disabled = self.busy.is_some()
                || (task == Task::Run && self.graph.draft.nodes.is_empty())
                || task.blocked(self).is_some();
            let style = if task == recommended {
                ButtonStyle::Filled
            } else {
                ButtonStyle::Tinted
            };
            let button = ActionButton::new(
                id,
                label,
                cx.listener(move |s, _, w, cx| {
                    // The project can change while the panel is open. Revalidate
                    // its identity before using the ordinary command dispatcher.
                    if s.pid() == project && s.busy.is_none() && s.reference_lesson().is_some() {
                        task.perform(s, w, cx);
                    }
                }),
            )
            .small()
            .style(style)
            .disabled(disabled);
            actions = actions.child(probe(id, button));
        }
        // Keep every shortcut visible, even for a translated or unusually
        // long parameter name. Only the explanation can scroll.
        let copy = div()
            .relative()
            .w_full()
            .min_h_0()
            .child(
                div()
                    .id("orb-reference-copy")
                    .w_full()
                    .max_h(px(80.))
                    .overflow_y_scroll()
                    .track_scroll(&self.coach.orb.scroll)
                    .pr(px(5.))
                    .child(text(hint, 13., ink(p)).line_height(px(20.))),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::vertical(&self.coach.orb.scroll)),
            );
        Some(
            col()
                .w_full()
                .min_w_0()
                .gap(px(7.))
                .child(copy)
                .child(actions),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{ACTIONS, Task, recommendation};

    #[test]
    fn changes_awaiting_a_run_do_not_suggest_reversing_the_edit() {
        assert_eq!(
            recommendation(false, false, false, true),
            Task::ReadTutorial
        );
        assert_eq!(recommendation(false, true, false, true), Task::TuneTutorial);
        assert_eq!(recommendation(true, true, false, true), Task::Run);
        assert_eq!(recommendation(true, true, true, true), Task::Run);
        assert_eq!(
            recommendation(false, true, true, true),
            Task::CompareTutorial
        );
        assert_eq!(
            recommendation(false, true, false, false),
            Task::LessonResult
        );
    }

    #[test]
    fn compact_shortcuts_have_unique_replay_targets() {
        for (i, (task, id, label)) in ACTIONS.iter().enumerate() {
            assert!(label.chars().count() <= 2);
            assert!(
                !ACTIONS[..i]
                    .iter()
                    .any(|(previous, key, _)| previous == task || key == id)
            );
        }
    }
}
