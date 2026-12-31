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
    Port(String, bool, String),
    // Passive bounds for placement, never an explanation or a lesson target.
    Action,
    Number,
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
    pub(super) fn record(&self, what: Subject, priority: bool, bounds: Bounds<Pixels>) {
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
                !matches!(
                    h.what,
                    Subject::Action | Subject::Number | Subject::Reading | Subject::Feedback
                ) && h.bounds.contains(&pos)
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
        focused: Option<&str>,
    ) -> placement::Obstacles {
        let hits = self.0.borrow();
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
        let mut avoid = placement::Obstacles {
            target: target.map(|b| b.dilate(px(placement::HIGHLIGHT_PADDING))),
            ..Default::default()
        };
        // Keep page choices reachable while guiding navigation or inspecting
        // a table. Even a toolbar hint can crowd the rail when a long title
        // forces a second row. Score the rail once, regardless of its length.
        let keep_rail = matches!(selected, Some(Subject::Page(_)))
            || (selected.is_some() && hits.iter().any(|h| h.what == Subject::Number));
        if keep_rail
            && let Some(rail) = hits
                .iter()
                .filter(|hit| matches!(hit.what, Subject::Page(_)))
                .map(|hit| hit.bounds)
                .reduce(|a, b| a.union(&b))
        {
            avoid.actions.push(rail);
        }
        for t in &*hits {
            if matches!(&t.what, Subject::Page(_) | Subject::Control(_))
                && t.bounds.size.height <= px(44.)
            {
                avoid.controls.push(t.bounds.dilate(px(3.)));
            }
            match &t.what {
                Subject::Port(..) if picking => {
                    // The picker also accepts a click on the name. Keep both
                    // the name and its circle free of the floating launcher.
                    avoid.actions.push(t.bounds);
                    continue;
                }
                Subject::Action => {
                    avoid.actions.push(t.bounds);
                    continue;
                }
                // When numeric columns occupy the right half of the grid,
                // the compact quick-statistics toolbar is one of the few
                // remaining slots. Keep all of its real actions clickable.
                Subject::Control(id)
                    if matches!(
                        id.as_str(),
                        "quick-adjust"
                            | "quick-draft"
                            | "quick-details"
                            | "quick-trace"
                            | "quick-keep-one"
                            | "quick-all"
                            | "import-suggest"
                            | "row-details"
                            | "chart-switch"
                            | "columns"
                            | "read-evidence"
                            | "back-results"
                            | "load-all"
                            | "review-result"
                            | "copy-result"
                    ) =>
                {
                    avoid.actions.push(t.bounds);
                    continue;
                }
                // A read-only page overview must leave the preview itself
                // readable. During a real import the actions take priority.
                Subject::Control(id)
                    if matches!(id.as_str(), "confirm-import" | "mapping" | "source-options")
                        && !matches!(selected, Some(Subject::Region(_))) =>
                {
                    avoid.actions.push(t.bounds);
                    continue;
                }
                // A file dialog can fill the entire compact window. Its two
                // large browsing regions are safe resting places, but the
                // buttons and inputs around them must stay clickable, even
                // when the user previously parked the orb over the footer.
                Subject::Control(id)
                    if matches!(
                        id.as_str(),
                        "form-commit"
                            | "file-accept"
                            | "file-cancel"
                            | "file-name"
                            | "file-new-folder-name"
                            | "file-new-folder"
                            | "file-search"
                            | "file-address"
                            | "file-back"
                            | "file-up"
                            | "file-go"
                            | "file-refresh"
                            | "file-retry"
                            | "file-close"
                    ) =>
                {
                    avoid.actions.push(t.bounds);
                    continue;
                }
                Subject::Region("workflow-list") => {
                    // Outlines are real navigation. The expanded helper must not
                    // cover the list used to enter a collapsed component.
                    avoid.actions.push(t.bounds);
                    continue;
                }
                Subject::Region("reading-full") => {
                    // Keep the beginning of the document heading and its ID
                    // visible even when the other side has to host the card.
                    let mut heading = t.bounds;
                    heading.size.width = heading.size.width.min(px(136.));
                    avoid.content.push(heading);
                    continue;
                }
                Subject::Reading => {
                    avoid.content.push(t.bounds);
                    continue;
                }
                Subject::Number => {
                    // A virtualized grid exposes only its visible cells. Merge
                    // them per column so placement cost stays independent of
                    // how many rows fit on the display.
                    if let Some(column) = avoid
                        .numbers
                        .iter_mut()
                        .find(|b| b.left() == t.bounds.left() && b.right() == t.bounds.right())
                    {
                        *column = column.union(&t.bounds);
                    } else {
                        avoid.numbers.push(t.bounds);
                    }
                    continue;
                }
                Subject::Field(key) if focused == Some(key.as_str()) => {
                    avoid.content.push(t.bounds);
                    continue;
                }
                _ => {}
            }
            // The monitor and guide live in the navigation rail. When space
            // is tight, a card may cover the rail before a document action
            // or its preview. A selected rail item still wins as the target.
            let in_document = match &t.what {
                Subject::Control(id) => !matches!(id.as_str(), "resource-open" | "guide-open"),
                Subject::Ranking(..) => true,
                Subject::Field(_) => t.priority,
                // A temporary notice spans the whole bottom strip. It cannot
                // displace an open tutorial card onto the user's next action.
                Subject::Feedback => target.is_none(),
                _ => false,
            };
            if Some(&t.what) == selected || in_document {
                avoid.other.push(t.bounds.dilate(px(5.)));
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

    /// A reading guide can group related controls (for example, a column
    /// heading and its selected value) without creating another hit target.
    pub(super) fn for_each_visible(&self, mut visit: impl FnMut(&Subject, Bounds<Pixels>)) {
        for hit in self.0.borrow().iter() {
            visit(&hit.what, hit.bounds);
        }
    }

    pub(super) fn table_dock(
        &self,
        viewport: Size<Pixels>,
        home: Point<Pixels>,
        avoid: &placement::Obstacles,
    ) -> Option<Point<Pixels>> {
        // Use reserved blank space, never text, to park the collapsed
        // launcher when a document is open or a file is being inspected.
        if let Some(gap) = self.bounds_of(&Subject::Region("launcher-gap"), None) {
            let d = px(placement::ORB);
            let ball = Bounds::new(gap.center() - point(d / 2., d / 2.), size(d, d));
            if ball.dilate(px(2.)).is_contained_within(&gap) && !avoid.obstructed(ball.origin) {
                return Some(ball.origin);
            }
        }
        if avoid.numbers.is_empty() {
            return None;
        }
        let table = self.bounds_of(&Subject::Region("results-view"), None)?;
        let search = self.bounds_of(&Subject::Control("grid-search".into()), None)?;
        let adjust = self.bounds_of(&Subject::Control("quick-adjust".into()), None)?;
        let ball = avoid.table_dock(viewport, home, table, search, adjust)?;
        // The search field may have just a pixel to spare. Test real control
        // bounds, without the cosmetic margins used by the general solver.
        let hit = ball.dilate(px(0.5));
        (!self.0.borrow().iter().any(|h| {
            matches!(h.what, Subject::Page(_) | Subject::Control(_))
                && h.bounds.size.height <= px(44.)
                && h.bounds.intersects(&hit)
        }))
        .then_some(ball.origin)
    }
}

impl Studio {
    pub(crate) fn launcher_gap(&self) -> Div {
        if !self.coach.orb.expanded
            && self.prefs.orb_position.is_none()
            && self.orb_available()
            && self.orb_on_page()
        {
            self.orb_register(
                gap().relative().h(px(60.)),
                Subject::Region("launcher-gap"),
                false,
            )
        } else {
            gap()
        }
    }

    #[cfg(feature = "capture")]
    pub(crate) fn orb_control_bounds(&self, key: &'static str) -> Option<Bounds<Pixels>> {
        self.coach
            .orb
            .targets
            .bounds_of(&Subject::Control(key.into()), None)
    }

    pub(crate) fn orb_region<T: Styled + ParentElement>(&self, child: T, id: &'static str) -> T {
        if self.orb_inspecting()
            || self.orb_touring()
            || id == "reading-full"
            || (id == "workflow-list" && self.coach.orb.expanded)
            || (id == "results-view"
                && !self.coach.orb.expanded
                && self.prefs.orb_position.is_none())
            || self.coach.orb.measuring == Some(Subject::Region(id))
            || (id == "import-fields"
                && matches!(
                    self.coach.orb.measuring,
                    Some(Subject::Region("import-columns" | "import-body"))
                ))
            || (id == "reading-docs" && self.short_active())
            || (matches!(id, "corpus-table" | "reading-docs") && self.reference_active())
            || cfg!(feature = "capture")
        {
            self.orb_mark(child, Subject::Region(id))
        } else {
            child
        }
    }
    /// Subregions are passive measurements. They don't replace the enclosing
    /// help topic in the picker, or install a mouse or keyboard handler.
    pub(crate) fn orb_subregion<T: Styled + ParentElement>(&self, child: T, id: &'static str) -> T {
        if self.coach.orb.measuring == Some(Subject::Region(id)) {
            self.orb_mark(child.relative(), Subject::Region(id))
        } else {
            child
        }
    }
    pub(crate) fn orb_measure_grid(&self) -> bool {
        matches!(
            self.coach.orb.measuring,
            Some(Subject::Column(..) | Subject::Region("corpus-table" | "first-terms"))
        )
    }
    fn orb_measure_field(&self) -> Option<&str> {
        match &self.coach.orb.measuring {
            Some(Subject::Field(key)) => Some(key),
            _ => None,
        }
    }
    pub(crate) fn orb_needs_field(&self, key: impl FnOnce() -> String) -> bool {
        self.orb_measure_field().is_some_and(|target| {
            let key = key();
            target == key || (target == "name" && key == "description")
        })
    }
    pub(crate) fn orb_form_title<T: Styled + ParentElement>(&self, child: T) -> T {
        if matches!(self.orb_measure_field(), Some("name" | "preview_three")) {
            self.orb_register(child.relative(), Subject::Region("form-title"), false)
        } else {
            child
        }
    }
    pub(crate) fn orb_inspecting(&self) -> bool {
        matches!(self.coach.orb.card, Some(Card::Pick | Card::Describe(_)))
    }
    pub(crate) fn orb_picking(&self) -> bool {
        matches!(self.coach.orb.card, Some(Card::Pick))
    }
    pub(crate) fn orb_focused_key(&self) -> Option<&str> {
        self.coach.orb.focused_field.as_deref()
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
    // Name the real submit button for practice without changing its behavior.
    pub(crate) fn orb_form_commit<T: ParentElement + Styled>(&self, control: T) -> T {
        if self.practice_visible() {
            self.orb_register(control, Subject::Control("form-commit".into()), true)
        } else {
            self.orb_register(control.relative(), Subject::Action, false)
        }
    }

    /// A resting sphere can use gaps between controls. Register only their
    /// clipped bounds, without making the nested controls explanation targets.
    /// An open reader already follows the full field or the lesson target.
    pub(crate) fn orb_resting_control<T: ParentElement + Styled>(&self, control: T) -> T {
        if self.orb_available() && !self.coach.orb.expanded {
            self.orb_form_action(control)
        } else {
            control
        }
    }

    /// Passive action bounds do not take over a field's click-to-explain target.
    pub(crate) fn orb_form_action<T: ParentElement + Styled>(&self, control: T) -> T {
        self.orb_register(control.relative(), Subject::Action, false)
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
            Subject::Action | Subject::Number | Subject::Reading | Subject::Feedback => return None,
            Subject::Region(id)=>orientation::region_info(id)?,

            Subject::Field(id) => self.editor.as_ref()?.orb_explain(id)?,
            Subject::Column(key, row) => {
                if row.is_some_and(|at| self.grid.items.visible.get(at.slot)!=Some(&at.record)) { return None }
                self.orb_column_explanation(key, row.map(|at|at.record))?
            },
            Subject::Node(id) => self.orb_node_explanation(id)?,
            Subject::NodeParams(id) => self.orb_params_explanation(id)?,
            Subject::Port(id, output, port_id) => self.orb_port_explanation(id, *output, port_id)?,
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
        let import_help = match id {
            "import-dedupe" => Some((
                "切换去重方式",
                "每个数字是该方式预计导入的总行数。问卷可选「保留独立行」，同一编号只留一份时选「按编号去重」。",
            )),
            "import-review" => Some((
                "核对导入结果",
                "按原始字段分组查看每份文件的保留数量、跳过原因和编号冲突。可选择整批的去重方式。",
            )),
            "form-cancel" => Some((
                "关闭当前窗口",
                "返回上一个页面，不提交这次填写的内容。已经导出的文件会保留。",
            )),
            "import-suggest"
                if self.import_suggestion().is_some_and(|next| {
                    next["text_build"] == self.import.template["text_build"]
                }) =>
            {
                Some((
                    "补充映射",
                    "文件里还识别出了描述文档的列。按卡片上的建议更新预览，只补充这些列的用途，正文保持原样。",
                ))
            }
            "import-suggest" => Some((
                "使用建议",
                "采用卡片中的正文列和元数据匹配，更新当前文件的预览。确认导入前仍可调整。",
            )),
            "exclude-source" => Some((
                "移出本批",
                "移除当前文件后重新核对其余文件。原始文件会保留。",
            )),
            "confirm-import" if !self.import.stale && self.import.blocked_file().is_some() => {
                Some((
                    "先处理没有有效记录的文件",
                    "按提示调整读取设置、正文列或去重方式。若有多份文件，也可以将当前文件移出本批。",
                ))
            }
            _ => None,
        };
        if let Some((title, body)) = import_help {
            return Answer {
                title: title.into(),
                body: body.into(),
                next: None,
            };
        }
        // Keep reverse lookup and forward highlighting on a single source of
        // truth. A row with multiple possible meanings must not guess a write.
        let special = match id {
            key if results::CompareSide::from_control(key).is_some() => Some(Task::CompareSources),
            "corpus-view" => Some(Task::ChooseView),
            "copy-result" => Some(Task::CopyRow),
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
    use super::{Bounds, Page, Pixels, Subject, Targets, page_hint, placement, point, px, size};
    fn rect(x: f32, side: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(x)), size(px(side), px(side)))
    }
    #[test]
    fn prefer_local_controls_and_discard_stale_frames() {
        let hits = Targets::default();
        let tiny = Subject::Port("id".into(), true, "table".into());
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
            hits.obstacles(Some(&node), Some(pointer), false, None)
                .target,
            Some(rect(10., 60.).dilate(px(9.)))
        );
    }
    #[test]
    fn avoid_secondary_actions_without_promoting_them_to_the_tutorial_target() {
        let t = Targets::default();
        let secondary = rect(100., 35.);
        t.record(Subject::Control("source-options".into()), false, secondary);
        let avoid = t.obstacles(None, None, false, None);
        assert!(avoid.target.is_none());
        assert_eq!(avoid.actions, [secondary]);
        let region = Subject::Region("import-fields");
        t.record(region.clone(), false, rect(200., 20.));
        let overview = t.obstacles(Some(&region), None, false, None);
        assert!(overview.actions.is_empty());
        assert!(
            overview
                .other
                .iter()
                .any(|b| b.contains(&secondary.center()))
        );
        assert!(overview.target.unwrap().contains(&rect(200., 20.).center()));
    }
    #[test]
    fn page_hint_leaves_the_other_destinations_clickable_above_a_compact_grid() {
        let hits = Targets::default();
        let area =
            |x, y, width, height| Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
        let view = size(px(724.), px(501.14));
        let panel = size(px(325.), px(126.));
        let workflow = Subject::Page(Page::Workflow);
        let overview = area(16., 59., 44., 30.);
        let target = area(16., 184., 44., 30.);
        hits.record(Subject::Page(Page::Overview), false, overview);
        hits.record(workflow.clone(), false, target);
        hits.record(
            Subject::Page(Page::Settings),
            false,
            area(16., 460., 44., 30.),
        );
        let tools = area(435., 91., 265., 29.);
        let reader = Subject::Control("read-evidence".into());
        hits.record(reader.clone(), false, tools);
        hits.record(Subject::Number, false, area(285., 193., 344., 298.));
        assert_eq!(hits.obstacles(None, None, false, None).actions, [tools]);
        for subject in [&workflow, &reader] {
            let avoid = hits.obstacles(Some(subject), None, false, None);
            assert_eq!(avoid.actions.len(), 2);
            for parked in [placement::orb(view, None), point(px(260.), px(138.))] {
                let (ball, card) = placement::place(view, parked, panel, &avoid);
                for b in [
                    Bounds::new(ball, size(px(placement::ORB), px(placement::ORB))),
                    Bounds::new(card, panel),
                ] {
                    assert!(
                        !b.intersects(&overview) && !b.intersects(&target) && !b.intersects(&tools),
                        "{subject:?} {b:?}"
                    );
                }
            }
        }
    }
    #[test]
    fn compact_quick_controls_take_priority_over_numeric_columns() {
        let hits = Targets::default();
        let area =
            |x, y, width, height| Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
        let actions = [
            ("quick-adjust", area(459., 91., 68., 28.)),
            ("quick-draft", area(533., 91., 90., 28.)),
            ("quick-details", area(630., 91., 65., 28.)),
            ("quick-keep-one", area(609., 132., 88., 28.)),
        ];
        for (id, b) in actions {
            hits.record(Subject::Control(id.into()), false, b);
        }
        hits.record(Subject::Number, false, area(285., 208., 420., 287.));
        hits.record(
            Subject::Control("row-details".into()),
            false,
            area(665., 166., 33., 28.),
        );
        hits.record(
            Subject::Control("navigation".into()),
            false,
            area(12., 285., 49., 38.),
        );
        let avoid = hits.obstacles(None, None, false, None);
        assert_eq!(avoid.actions.len(), actions.len() + 1);
        let screen = size(px(724.), px(501.));
        for start in [point(px(465.), px(108.)), placement::orb(screen, None)] {
            assert!(avoid.obstructed(start));
            assert!(!avoid.obstructed(placement::clear_orb(screen, start, &avoid)));
        }
    }
    #[test]
    fn empty_toolbar_space_must_fit_the_whole_launcher() {
        let screen = size(px(724.), px(501.));
        let home = placement::orb(screen, None);
        for (width, fits) in [(130., true), (40., false)] {
            let hits = Targets::default();
            let slot = Bounds::new(point(px(203.), px(11.)), size(px(width), px(60.)));
            hits.record(Subject::Region("launcher-gap"), false, slot);
            let mut avoid = placement::Obstacles::default();
            let dock = hits.table_dock(screen, home, &avoid);
            assert_eq!(dock.is_some(), fits);
            if let Some(dock) = dock {
                assert_eq!(dock, slot.center() - point(px(26.), px(26.)));
            }
            avoid.actions.push(slot);
            assert_eq!(hits.table_dock(screen, home, &avoid), None);
        }
    }

    #[test]
    fn collapsed_table_dock_ignores_selection_scroll_and_search_focus() {
        let window = size(px(724.), px(501.));
        let home = placement::orb(window, None);
        let area =
            |x, y, width, height| Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
        let table = area(90., 169., 612., 310.);
        let search = area(236., 129.25, 277., 34.);
        let adjust = area(459., 91., 68., 28.);
        let query = Subject::Control("grid-search".into());
        let expected = point(px(370.), px(76.25));
        for (y, offset, focused) in [(210., 0., false), (251., 0., false), (425., 15., true)] {
            let hits = Targets::default();
            hits.record(Subject::Region("results-view"), false, table);
            hits.record(query.clone(), false, search);
            hits.record(Subject::Control("quick-adjust".into()), false, adjust);
            hits.record(Subject::Reading, false, area(90., y, 612., 39.));
            hits.record(
                Subject::Number,
                false,
                area(328., 219. - offset, 345., 255.),
            );
            let mut avoid = hits.obstacles(focused.then_some(&query), None, false, None);
            if focused {
                avoid.actions.push(search);
            }
            assert_eq!(hits.table_dock(window, home, &avoid), Some(expected));
            // A short table, or a toolbar without enough free space, should
            // defer to the normal solver instead of moving the launcher.
            let short = placement::Obstacles {
                numbers: vec![area(328., 219., 345., 24.)],
                ..Default::default()
            };
            assert!(hits.table_dock(window, home, &short).is_none());
            hits.record(
                Subject::Control("extra".into()),
                false,
                area(400., 92., 54., 26.),
            );
            assert!(hits.table_dock(window, home, &avoid).is_none());
            hits.reset();
            assert!(hits.table_dock(window, home, &avoid).is_none());
        }
    }
    #[test]
    fn compact_selectors_keep_their_hit_area_before_focus() {
        let hits = Targets::default();
        let button = Bounds::new(point(px(49.), px(239.)), size(px(620.), px(35.)));
        hits.record(Subject::Action, false, button);
        let avoid = hits.obstacles(None, None, false, None);
        let screen = size(px(724.), px(501.));
        let home = placement::orb(screen, Some([0.94, 0.5]));
        assert!(avoid.obstructed(home));
        assert!(!avoid.obstructed(placement::clear_orb(screen, home, &avoid)));
    }
    #[test]
    fn file_footer_stays_clickable_even_when_the_saved_orb_covers_create() {
        let hits = Targets::default();
        let button = Bounds::new(point(px(634.), px(435.)), size(px(53.), px(30.)));
        let input = Bounds::new(point(px(99.), px(432.)), size(px(463.), px(35.)));
        let list = Bounds::new(point(px(169.), px(134.)), size(px(534.), px(284.)));
        hits.record(Subject::Control("file-list".into()), false, list);
        hits.record(
            Subject::Control("file-new-folder-name".into()),
            false,
            input,
        );
        hits.record(Subject::Control("file-accept".into()), false, button);
        let avoid = hits.obstacles(None, None, false, None);
        assert_eq!(avoid.actions, [input, button]);
        assert!(avoid.target.is_none());
        let screen = size(px(724.), px(501.));
        let saved = placement::orb(screen, Some([1., 1.]));
        assert!(avoid.obstructed(saved));
        assert!(!avoid.obstructed(placement::clear_orb(screen, saved, &avoid)));
    }
    #[test]
    fn passive_controls_and_numbers_follow_the_live_frame_only() {
        let hits = Targets::default();
        let action = rect(21., 20.);
        let first = rect(60., 11.);
        let second = Bounds::new(point(first.left(), px(90.)), first.size);
        hits.record(Subject::Action, false, action);
        hits.record(Subject::Number, false, first);
        hits.record(Subject::Number, false, second);
        hits.record(Subject::Field("body".into()), false, rect(150., 66.));
        let avoid = hits.obstacles(None, None, false, Some("body"));
        assert_eq!(avoid.actions, [action]);
        assert_eq!(avoid.content, [rect(150., 66.)]);
        assert_eq!(avoid.numbers, [first.union(&second)]);
        assert!(avoid.target.is_none());
        assert!(hits.hit(action.center()).is_none() && hits.hit(first.center()).is_none());
        hits.reset();
        let empty = hits.obstacles(None, None, false, None);
        assert!(empty.actions.is_empty() && empty.content.is_empty() && empty.numbers.is_empty());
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
        let avoid = hits.obstacles(None, None, false, None);
        assert!(avoid.other.is_empty());
        assert_eq!(avoid.actions, [rect(300., 30.)]);
        let aimed = hits.obstacles(Some(&monitor), None, false, None);
        assert!(aimed.target.unwrap().contains(&rect(42., 32.).center()));
    }
    #[test]
    fn transient_feedback_never_displaces_a_guided_target_or_intercepts_inspection() {
        let hits = Targets::default();
        let strip = rect(250., 120.);
        hits.record(Subject::Feedback, false, strip);
        assert!(hits.hit(strip.center()).is_none());
        assert_eq!(hits.obstacles(None, None, false, None).other.len(), 1);
        hits.record(Subject::Control("mapping".into()), true, rect(110., 30.));
        hits.record(Subject::Reading, false, rect(160., 40.));
        assert!(
            !hits
                .obstacles(None, None, false, None)
                .other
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
            t.obstacles(None, None, false, None).target,
            Some(rect(10., 20.).dilate(px(9.)))
        );
        assert!(t.obstacles(None, None, true, None).target.is_none());
    }
}
