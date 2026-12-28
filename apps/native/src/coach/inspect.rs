//! Visible controls advertise their semantic identity during GPUI prepaint.
//! Registrations are clipped to the current viewport, replaced every frame and
//! never used as screen coordinates for executing a command.
use super::{
    answers::Answer,
    orb::Card,
    tasks::{TASKS, Task},
    *,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Subject {
    Region(&'static str),
    Page(Page),
    Metric(Page, usize),
    Year(String, usize),
    Ranking(Page, &'static str),
    Control(SharedString),
    Column(String, Option<crate::grid::GridRow>),
    Field(String),
    Node(String),
    NodeParams(String),
    Ports(String, bool),
    Reading,
    Feedback,
}
#[derive(Clone)]
pub(super) struct Hit {
    pub what: Subject,
    pub bounds: Bounds<Pixels>,
    priority: bool,
}
#[derive(Default, Clone)]
pub(super) struct Targets(Rc<RefCell<Vec<Hit>>>);
impl Targets {
    pub fn reset(&self) {
        self.0.borrow_mut().clear();
    }
    fn record(&self, what: Subject, priority: bool, bounds: Bounds<Pixels>) {
        if bounds.size.width >= px(1.) && bounds.size.height >= px(1.) {
            self.0.borrow_mut().push(Hit {
                what,
                priority,
                bounds,
            });
        }
    }
    pub fn hit(&self, pos: Point<Pixels>) -> Option<Hit> {
        // Prefer the actual field, cell or port to its enclosing row.
        self.0
            .borrow()
            .iter()
            .rev()
            .filter(|h| {
                !matches!(h.what, Subject::Reading | Subject::Feedback) && h.bounds.contains(&pos)
            })
            .min_by_key(|h| {
                let b = h.bounds.size;
                let simple = matches!(h.what, Subject::Control(_) | Subject::Page(_));
                (
                    matches!(h.what, Subject::Region(_)),
                    (b.width.as_f32() * b.height.as_f32()).round() as u64,
                    simple,
                )
            })
            .cloned()
    }
    pub fn priority(&self) -> Option<Subject> {
        let hits = self.0.borrow();
        hits.iter()
            .rev()
            .find(|h| h.priority && !matches!(h.what, Subject::Reading))
            .or_else(|| hits.iter().rev().find(|h| h.priority))
            .map(|h| h.what.clone())
    }
    pub fn obstacles(
        &self,
        selected: Option<&Subject>,
        picked_at: Option<Point<Pixels>>,
        picking: bool,
    ) -> Vec<Bounds<Pixels>> {
        let hits = self.0.borrow();
        let mut avoid = Vec::new();
        let target = if let Some(what) = selected {
            self.bounds_of(what, picked_at)
        } else {
            hits.iter()
                .rev()
                .find(|t| t.priority && !picking)
                .or_else(|| {
                    hits.iter()
                        .rev()
                        .find(|t| matches!(t.what, Subject::Reading) && !t.priority && !picking)
                })
                .map(|t| t.bounds)
        };
        if let Some(bounds) = target {
            avoid.push(bounds.dilate(px(9.)));
        } else {
            // Keep the first slot for the single hard target.
            avoid.push(Bounds::default());
        }
        for t in &*hits {
            // The monitor and guide live in the navigation rail. When space
            // is tight, a card may cover the rail before a document action
            // or its preview. A selected rail item still wins as the target.
            let in_document = match &t.what {
                Subject::Control(id) => !matches!(id.as_str(), "resource-open" | "guide-open"),
                Subject::Reading | Subject::Ranking(..) => true,
                Subject::Field(_) => t.priority,
                // A temporary notice spans the whole bottom strip. It cannot
                // displace an open tutorial card onto the user's next action.
                Subject::Feedback => target.is_none(),
                _ => false,
            };
            if Some(&t.what) == selected || in_document {
                avoid.push(t.bounds.dilate(px(5.)));
            }
        }
        avoid
    }
    #[cfg(feature = "capture")]
    pub(super) fn example(
        &self,
        matches: impl Fn(&Subject) -> bool,
    ) -> Option<(Subject, Bounds<Pixels>)> {
        self.0
            .borrow()
            .iter()
            .filter(|h| matches(&h.what))
            .filter(|h| {
                self.hit(h.bounds.center())
                    .is_some_and(|at| at.what == h.what)
            })
            .max_by_key(|h| (h.bounds.size.width.as_f32() * h.bounds.size.height.as_f32()) as u64)
            .map(|h| (h.what.clone(), h.bounds))
    }

    // A node can be visible both in the outline and on the canvas. Follow
    // the instance the user pointed at, even if another paints above it.
    pub fn bounds_of(
        &self,
        what: &Subject,
        picked_at: Option<Point<Pixels>>,
    ) -> Option<Bounds<Pixels>> {
        self.0
            .borrow()
            .iter()
            .rev()
            .filter(|h| &h.what == what)
            .min_by_key(|h| {
                picked_at.map_or((false, 0), |p| {
                    (
                        !h.bounds.contains(&p),
                        ((p - h.bounds.center()).magnitude() * 10.) as u64,
                    )
                })
            })
            .map(|h| h.bounds)
    }
}

impl Studio {
    pub(crate) fn orb_region<T: Styled + ParentElement>(&self, child: T, id: &'static str) -> T {
        if self.orb_inspecting() || self.orb_touring() || cfg!(feature = "capture") {
            self.orb_mark(child, Subject::Region(id))
        } else {
            child
        }
    }
    pub(crate) fn orb_inspecting(&self) -> bool {
        matches!(self.coach.orb.card, Some(Card::Pick | Card::Describe(_)))
    }
    pub(crate) fn orb_mark<T: ParentElement + Styled>(&self, control: T, subject: Subject) -> T {
        // A passive measurement for the independent replay. No assistant,
        // exercise or suggested target is enabled in this second project.
        #[cfg(feature = "capture")]
        if self.prefs.orb_hidden {
            let id = match &subject {
                Subject::Control(key) => format!("plain-{key}"),
                Subject::Page(page) => format!("plain-page-{}", page.label()),
                _ => return control,
            };
            return control.child(
                canvas(
                    move |b, w, cx| {
                        gpui_liquid_glass::capture::record(&id, &[b, w.content_mask().bounds], cx);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        }
        if !self
            .coach
            .orb
            .scope
            .is_some_and(|scene| scene.allows(&subject))
            || !self.orb_available()
        {
            return control;
        }
        let focused = match &subject {
            Subject::Control(id) => self.coach_target() == Some(id.as_str()),
            Subject::Page(page) => self.coach_points_to(*page),
            Subject::Field(key) => self
                .editor
                .as_ref()
                .is_some_and(|e| e.coach_index().is_some_and(|i| e.form.orb_key(i) == *key)),
            _ => false,
        };
        self.orb_register(control, subject, focused)
    }
    // During exercises only, the real submit button can be the exclusive target.
    pub(crate) fn orb_form_commit<T: ParentElement + Styled>(&self, control: T) -> T {
        if self.practice_locked() {
            self.orb_register(control, Subject::Control("form-commit".into()), true)
        } else {
            self.orb_exclusion(control)
        }
    }

    pub(crate) fn orb_exclusion<T: ParentElement + Styled>(&self, control: T) -> T {
        self.orb_register(control, Subject::Reading, false)
    }
    pub(crate) fn orb_reading_target<T: ParentElement + Styled>(&self, control: T) -> T {
        if !self.orb_on_page() {
            return control;
        }
        self.orb_register(control, Subject::Reading, true)
    }
    fn orb_register<T: ParentElement + Styled>(
        &self,
        control: T,
        subject: Subject,
        focused: bool,
    ) -> T {
        let targets = self.coach.orb.targets.clone();
        control.child(
            canvas(
                move |b, w, _| {
                    targets.record(subject, focused, b.intersect(&w.content_mask().bounds))
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }

    pub(super) fn orb_describe(&self, what: &Subject) -> Option<Answer> {
        let pair = match what {
            Subject::Reading | Subject::Feedback => return None,
            Subject::Region(id)=>orientation::region_info(id)?,

            Subject::Field(id) => self.editor.as_ref()?.orb_explain(id)?,
            Subject::Column(key, row) => {
                if row.is_some_and(|at| self.grid.items.visible.get(at.slot)!=Some(&at.record)) { return None }
                self.orb_column_explanation(key, row.map(|at|at.record))?
            },
            Subject::Node(id) => self.orb_node_explanation(id)?,
            Subject::NodeParams(id) => self.orb_params_explanation(id)?,
            Subject::Ports(id, output) => self.orb_ports_explanation(id, *output)?,
            Subject::Page(page) => (page.label().into(), page_hint(*page).into()),
            Subject::Metric(page, n) => {
                let (title,detail)=match page {
                    Page::Corpus=>("语料文档","已经导入项目的文档总数。一份表格可以导入多篇文档，每篇有自己的正文和元数据。"),
                    Page::Dictionary=>("已启用词表","统计已开启的词表，不是词条数量。到词表中心查看规则，再核对工作流是否用到了这些词表。"),
                    Page::Workflow=>("流程节点","已保存工作流中各处理步骤的总数。打开工作流可以查看连线和参数。"),
                    Page::History=>("运行次数","记录里保存的运行总数。选一次运行，回看当时的输入、配置和输出。"),
                    _=>return None,
                };
                (format!("{title} · {n}"),detail.into())
            }
            Subject::Year(year,n) => (format!("{year} 年 · {n} 篇"),
                "柱高表示标记为这个年份的文档篇数。可以打开语料库，查看这一年的原始记录。".into()),
            Subject::Ranking(page,title) => ((*title).into(),if *page==Page::Results {
                "每行一个词，右侧是它在最近一次结果中的总出现次数。同篇里重复出现也会累计。点一行可查看相应词频记录。"
            } else {
                "按文档篇数从多到少列出前几项，右侧数字是对应篇数。点一行可以在语料库中只看这一组。"
            }.into()),
            Subject::Control(id) => return Some(self.orb_control_info(id)),
        };
        Some(Answer {
            title: pair.0,
            body: pair.1,
            next: None,
        })
    }

    fn orb_control_info(&self, key: &str) -> Answer {
        if let Some(browser) = self.files.as_ref()
            && let Some(answer) = orientation::browser::answer(browser, key)
        {
            return answer;
        }
        let id = if key == "empty-import-sheet" {
            "import-sheet"
        } else {
            key
        };
        // Keep reverse lookup and forward highlighting on a single source of
        // truth. A row with multiple possible meanings must not guess a write.
        let special = match id {
            "corpus-view" => Some(Task::ChooseView),
            "confirm-import" => Some(if self.import.stale {
                Task::Reinspect
            } else if rows(&self.import.preview["samples"])
                .iter()
                .any(|f| f["error"].is_string())
            {
                Task::RepairImport
            } else {
                Task::ConfirmImport
            }),
            "settings-monitor" | "resource-open" => Some(Task::Monitor),
            "run" => Some(Task::Run),
            "show-resources" => Some(Task::Sources),
            "grid-header" => match self.page {
                Page::Corpus => Some(Task::SortCorpus),
                Page::History => Some(Task::SortHistory),
                Page::Dictionary => Some(Task::SortDictionary),
                Page::Results => Some(Task::SortResults),
                Page::Experiments => Some(Task::SortExperiments),
                Page::Reviews => Some(Task::SortReviews),
                _ => None,
            },
            _ => None,
        };
        let action = special.or_else(|| {
            TASKS
                .iter()
                .copied()
                .filter(|&a| Goal::Action(a).target(self) == Some(id))
                .min_by_key(|a| (a.page() != self.page, a.blocked(self).is_some()))
        });
        if let Some(action) = action {
            let help = action.how();
            let reason = action.blocked(self);
            return Answer {
                title: action.title().into(),
                body: match reason {
                    Some(why) if !help.contains(why) => format!("{help} 当前条件：{why}"),
                    _ => help.into(),
                },
                next: Some(Goal::Action(action)),
            };
        }
        Answer {
            title: format!("{} · 当前页面", self.page.label()),
            body: format!("这个控件暂时没有单独说明。{}", page_hint(self.page)),
            next: None,
        }
    }
}

pub(super) fn page_hint(page: Page) -> &'static str {
    match page {
        Page::Projects => "创建、打开或备份项目。每个项目独立保存语料、词表、工作流和运行记录。",
        Page::Overview => "检查当前项目的资料、最近运行和分析进度，从上一次工作的位置继续。",
        Page::Corpus => {
            "导入或编辑文档，设置标题、年份、机构和正文。可把筛选出的文档作为工作流输入。"
        }
        Page::Dictionary => {
            "管理短语、停用词、同义词等规则。在工作流中连接词表，才能把对应规则应用到语料。"
        }
        Page::Workflow => "编排处理步骤。每个节点负责一项操作，连线把上一步的结果传给下一步。",
        Page::Results => "查看统计表和图形，选中词项回看原文，也可以把结果导出为文件。",
        Page::History => "对照历次运行，查看当时的输入、参数、日志和输出文件。",
        Page::Reviews => "逐项核对需要人工判断的记录，根据证据决定是否接受。",
        Page::Experiments => "让同一份资料按不同参数运行，比较处理结果和耗时。",
        Page::Models => "查看本机可用的语义模型、存储位置和校验状态。更改模型前可以先看用途。",
        Page::Settings => "调整主题、玻璃材质和动效，在计算设置中选择线程数或查看资源监控。",
    }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, Page, Pixels, Subject, Targets, page_hint, point, px, size};
    fn rect(x: f32, side: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(x)), size(px(side), px(side)))
    }
    #[test]
    fn prefer_local_controls_and_discard_stale_frames() {
        let hits = Targets::default();
        let tiny = Subject::Ports("id".into(), true);
        hits.record(tiny.clone(), false, rect(10., 12.));
        hits.record(Subject::Node("id".into()), false, rect(0., 65.));
        hits.record(Subject::Reading, false, rect(10., 8.));
        let pos = point(px(12.), px(12.));
        assert_eq!(hits.hit(pos).unwrap().what, tiny);
        hits.reset();
        assert!(hits.hit(pos).is_none());
        hits.record(Subject::Field("text".into()), false, rect(12., 0.));
        assert!(hits.hit(pos).is_none());
    }
    #[test]
    fn explanations_follow_the_page_catalog() {
        for page in Page::ALL {
            assert!(!page_hint(page).is_empty())
        }
    }
    #[test]
    fn duplicate_subjects_keep_the_clicked_instance() {
        let hits = Targets::default();
        let node = Subject::Node("n".into());
        hits.record(node.clone(), false, rect(10., 60.));
        hits.record(node.clone(), false, rect(250., 70.));
        let pointer = point(px(17.), px(37.));
        assert_eq!(hits.bounds_of(&node, Some(pointer)), Some(rect(10., 60.)));
        assert_eq!(
            hits.obstacles(Some(&node), Some(pointer), false)[0],
            rect(10., 60.).dilate(px(9.))
        );
    }
    #[test]
    fn avoid_secondary_actions_without_promoting_them_to_the_tutorial_target() {
        let t = Targets::default();
        let secondary = rect(100., 35.);
        t.record(Subject::Control("source-options".into()), false, secondary);
        let avoid = t.obstacles(None, None, false);
        assert!(avoid[0].is_empty());
        assert!(avoid[1..].iter().any(|b| b.contains(&secondary.center())));
    }
    #[test]
    fn prioritize_the_work_area_until_the_user_points_to_the_sidebar() {
        let hits = Targets::default();
        let monitor = Subject::Control("resource-open".into());
        hits.record(monitor.clone(), false, rect(42., 32.));
        hits.record(Subject::Control("guide-open".into()), false, rect(90., 32.));
        hits.record(
            Subject::Control("confirm-import".into()),
            false,
            rect(300., 30.),
        );
        let avoid = hits.obstacles(None, None, false);
        assert_eq!(avoid.len(), 2);
        assert!(avoid[1].contains(&rect(300., 30.).center()));
        let aimed = hits.obstacles(Some(&monitor), None, false);
        assert!(aimed[0].contains(&rect(42., 32.).center()));
    }
    #[test]
    fn transient_feedback_never_displaces_a_guided_target_or_intercepts_inspection() {
        let hits = Targets::default();
        let strip = rect(250., 120.);
        hits.record(Subject::Feedback, false, strip);
        assert!(hits.hit(strip.center()).is_none());
        assert_eq!(hits.obstacles(None, None, false).len(), 2);
        hits.record(Subject::Control("mapping".into()), true, rect(110., 30.));
        hits.record(Subject::Reading, false, rect(160., 40.));
        assert!(
            !hits
                .obstacles(None, None, false)
                .iter()
                .any(|r| r.contains(&strip.center()))
        );
    }
    #[test]
    fn preserve_foreground_action_before_secondary_regions() {
        let t = Targets::default();
        t.record(Subject::Reading, false, rect(60., 10.));
        t.record(Subject::Control("run".into()), true, rect(10., 20.));
        assert_eq!(
            t.obstacles(None, None, false)[0],
            rect(10., 20.).dilate(px(9.))
        );
        assert!(t.obstacles(None, None, true)[0].is_empty());
    }
}
