use super::{
    orb::Card,
    orientation::{Layer, Scene},
    *,
};
use gpui_liquid_glass::{ActionButton, ButtonStyle};
use overview::tutorial::probe;

impl Studio {
    pub(super) fn orb_heading(&self, p: Palette, cx: &Context<Self>) -> Div {
        let orb = &self.coach.orb;
        let scene = Scene::current(self);
        let index = self.orb_in_index();
        let settings = orb.settings;
        let menu = orb.menu && self.orb_guiding();
        let intro = self.orb_touring() && self.intro_name().is_some();
        let plain = !index && !settings && !menu && !intro;
        let task = plain && self.orb_guiding();
        let book = self
            .coach
            .book
            .as_ref()
            .filter(|_| task && self.coach.lesson());
        let back = index
            || settings
            || menu
            || !intro
                && matches!(
                    orb.card,
                    Some(Card::Describe(_) | Card::Reply(_) | Card::Choices(_))
                );
        let name = if index {
            if self.editor.is_some() {
                "查找字段"
            } else {
                "操作与练习"
            }
        } else if settings {
            "精灵设置"
        } else if menu {
            "练习步骤"
        } else if intro {
            ""
        } else if self.orb_blocked() {
            "当前窗口"
        } else if self.editor.is_some() {
            "字段说明"
        } else if self.coach.welcome {
            "从空白项目开始"
        } else if task {
            if book.is_some() {
                "跟着做"
            } else {
                "操作引导"
            }
        } else {
            match &orb.card {
                Some(Card::Describe(_)) => "控件说明",
                Some(Card::Reply(_)) => "本地解答",
                Some(Card::Choices(_)) => "相关操作",
                _ => "操作精灵",
            }
        };
        let mut head = row().w_full().flex_shrink_0().gap(px(3.));
        if back {
            head = head.child(probe(
                "orb-back",
                mini("orb-back", Icon::ArrowLeft, "返回", p).on_click(cx.listener(
                    |s, _, w, cx| {
                        if s.orb_in_index() {
                            s.close_finder(w, cx);
                        } else if s.coach.orb.settings || s.coach.orb.menu {
                            s.coach.orb.settings = false;
                            s.coach.orb.menu = false;
                            reset(&s.coach.orb.scroll);
                            cx.notify()
                        } else {
                            s.orb_home(w, cx);
                        }
                    },
                )),
            ));
        } else {
            head = head.child(icon(
                if intro || book.is_some() {
                    Icon::GraduationCap
                } else {
                    Icon::Sparkles
                },
                17.,
                p.blue,
            ));
        }
        head = head.child(
            bold(
                if intro {
                    self.intro_name().unwrap_or_default()
                } else {
                    name.into()
                },
                13.,
                ink(p),
            )
            .flex_shrink_0(),
        );
        if let Some(b) = book {
            head = head.child(probe(
                "coach-steps",
                link("coach-steps", format!("{} / {}", b.index + 1, b.len()), p).on_click(
                    cx.listener(|s, _, _, cx| {
                        s.coach.pause();
                        s.coach.orb.menu = true;
                        reset(&s.coach.orb.scroll);
                        cx.notify();
                    }),
                ),
            ));
        }
        head = head.child(gap());
        if plain && scene.can_tour() {
            head = head.child(probe(
                "orb-tour",
                link("orb-tour", "认识本页", p)
                    .on_click(cx.listener(|s, _, w, cx| s.start_intro(w, cx))),
            ));
        }
        if task {
            if self.coach.active_course().is_some() && !self.coach.completed() {
                let playing = self.coach.playing();
                head = head.child(probe(
                    "coach-play",
                    tool(
                        "coach-play",
                        if playing {
                            Icon::Pause
                        } else {
                            Icon::CirclePlay
                        },
                        if playing {
                            "暂停后续步骤，已开始的操作会完成"
                        } else {
                            "连续代做本课，跳过页面介绍。再次点击可暂停后续步骤"
                        },
                        playing,
                        cx,
                    )
                    .on_click(cx.listener(|s, _, w, cx| {
                        if s.coach.playing {
                            s.coach.pause();
                        } else if s.coach_can_act() && s.coach.lesson() {
                            s.coach.playing = true;
                            s.coach_do(w, cx);
                        }
                        cx.notify();
                    })),
                ));
            }
            if self.coach.goal.is_some() && self.coach.book.is_some() {
                head = head.child(probe(
                    "coach-back",
                    mini("coach-back", Icon::GraduationCap, "返回练习", p)
                        .on_click(cx.listener(|s, _, w, cx| s.coach_resume(w, cx))),
                ));
            }
            head = head.child(probe(
                "orb-ask",
                mini("orb-ask", Icon::Sparkles, "向精灵提问", p)
                    .on_click(cx.listener(|s, _, w, cx| s.orb_home(w, cx))),
            ));
        } else if plain && !self.orb_blocked() {
            if self.editor.is_some() {
                head = head.child(probe(
                    "orb-fields",
                    mini("orb-fields", Icon::TextSearch, "查找字段 · F2", p)
                        .on_click(cx.listener(|s, _, w, cx| s.find_fields(w, cx))),
                ));
            } else {
                head = head.child(probe(
                    "orb-index",
                    mini("orb-index", Icon::List, "全部操作和练习 · F2", p)
                        .on_click(cx.listener(|s, _, w, cx| s.coach_index(w, cx))),
                ));
            }
        }
        if !settings && !menu && !index && !task {
            head = head.child(probe(
                "orb-preferences",
                mini("orb-preferences", Icon::SlidersHorizontal, "精灵设置", p).on_click(
                    cx.listener(|s, _, _, cx| {
                        s.coach.orb.settings = true;
                        cx.notify();
                    }),
                ),
            ));
        }
        head.child(probe(
            "coach-hide",
            mini("coach-hide", Icon::X, "收起操作精灵", p)
                .on_click(cx.listener(|s, _, w, cx| s.orb_close(w, cx))),
        ))
    }

    pub(super) fn coach_tune_text(&self) -> Option<(&'static str, &'static str, String)> {
        if self.coach.active_stage() != Some(Stage::Graph(Step::Tune)) {
            return None;
        }
        plan::tuning_in_editor(
            self.coach.active_course()?,
            self.editor.as_ref()?.form.node_kind()?,
        )
    }

    fn exercise_sheet_copy(&self) -> Option<(String, String)> {
        let editor = self.editor.as_ref()?;
        let course = self.coach.active_course()?;
        let stage = self.coach.active_stage()?;
        // Read the live sheet without logging private fields or assuming the
        // recommended control was used to open it.
        let note=match (orientation::Scene::current(self).id,stage) {
            ("new-sheet",Stage::Table)=>format!("类型选「短语保护」，名称填「{}」，再点「创建」。新词表会出现在这个分类里。",lexicon::table_name(course)),
            ("entry",Stage::Phrase) if self.dict.kind=="phrase_lexicon"=>format!("在「词条或短语」填写「{}」，保持启用，点「保存词条」。",lexicon::phrase(course)),
            ("add-node",Stage::Graph(step @ (Step::Sources|Step::Prepare|Step::Analyze))) |
            ("connect",Stage::Graph(step @ Step::Wire))=>plan::picker_hint(self,course,step)?,
            ("compare-runs",Stage::Compare)=>"基准选第一次运行，对照选第二次。点「对比」，先核对处理篇数，再看改动的参数。".into(),
            ("export",Stage::Export)=>"保留 XLSX、CSV、PNG 和 HTML。若有「从已保存的数据表重新生成」，保持勾选。点「开始导出」后在项目的 exports 文件夹查看。".into(),
            _ if editor.form.title.starts_with("导出完成")=>"这里列出已经生成的文件。可以打开文件夹核对，或按 Esc 回到结果表。".into(),
            _=>return None,
        };
        Some((editor.form.title.clone(), note))
    }

    #[cfg(feature = "capture")]
    pub(crate) fn orb_current_help(&self, w: &Window, cx: &App) -> Option<String> {
        self.orb_field_copy(w, cx).map(|(_, detail)| detail)
    }

    pub(super) fn orb_field_copy(&self, w: &Window, cx: &App) -> Option<(String, String)> {
        let editor = self.editor.as_ref()?;
        if self
            .editor
            .as_ref()
            .is_some_and(|e| e.form.title == "运行对比")
            && let Some(note) = &self.coach.comparison
        {
            return Some(("这次改动的影响".into(), note.clone()));
        }
        let destination = editor.coach_destination(w, cx);
        let key = editor
            .orb_focused_field(w, cx)
            .or_else(|| editor.coach_index().map(|i| editor.form.orb_key(i)));
        if let Some((field, title, advice)) = self.coach_tune_text()
            && key.as_deref().is_none_or(|k| k == field)
        {
            return Some((title.into(), advice));
        }
        if editor.coach_index().is_none()
            && let Some(advice) = self.exercise_sheet_copy()
            && matches!(key.as_deref(), None | Some("name" | "source" | "label"))
        {
            return Some(advice);
        }
        if let Some(key) = key
            && let Some((title, mut details)) = editor.orb_explain(&key)
        {
            if let Some(hint) = editor.coach_hint()
                && editor
                    .coach_index()
                    .is_some_and(|i| editor.form.orb_key(i) == key)
            {
                details = format!("{details}\n{hint}");
            } else if let Some(advice) = self.coach_mapping_hint(&key) {
                details = format!("{details}\n{advice}");
            }
            if matches!(destination, Some((_, true))) {
                details = format!("先设置这项，才能填写目标字段。{details}");
            }
            return Some((title, details));
        }
        let fallback = if !self.coach.message.is_empty() {
            self.coach.message.clone()
        } else if let Some(hint) = editor.coach_hint() {
            hint.to_owned()
        } else if let Some(hint) = self.coach_mapping_hint("body") {
            hint
        } else if let Some((_, details)) = self.exercise_sheet_copy() {
            details
        } else if matches!(editor.form.intent, Intent::Read) {
            "这里是当前操作的结果。按 Esc 返回，精灵会保留刚才的进度。".into()
        } else {
            "点「指着问」再选一个字段，查看用途和填写方法。也可以按 F2 搜索字段，填好的内容会保留。"
                .into()
        };
        Some((editor.form.title.clone(), fallback))
    }

    pub(super) fn orb_modal_body(&self, p: Palette, cx: &Context<Self>) -> Div {
        let scene = Scene::current(self);
        let (title, detail) = match scene.layer {
            Layer::Confirm => (
                "等待你确认",
                "请核对弹窗中的对象和操作后果。点取消或按 Esc 可返回。精灵会在这里等你，不会代你确认。",
            ),
            Layer::Finder => (
                "查找并跳转",
                "在搜索框输入名称，按上下键选中项目、节点或命令。按 Enter 打开，按 Esc 返回原来的页面。",
            ),
            Layer::Guide => (
                "查阅使用指南",
                "在指南里搜索一个术语或功能，选择匹配的章节阅读。按 Esc 返回原来的操作，精灵会保留进度。",
            ),
            Layer::Monitor => (
                "资源监控",
                "这里显示本机资源和当前任务。先看系统还剩多少可用内存，再决定是否修改预留。关闭监控后会回到原来的页面。",
            ),
            Layer::Choices => (
                "选择候选项",
                "在候选列表中查找并选择要填写的值。按 Esc 可返回表单，保留刚才的输入。",
            ),
            _ => ("当前窗口", "处理完当前窗口后可以继续。"),
        };
        let mut body =
            col()
                .w_full()
                .gap(px(9.))
                .child(self.orb_copy(title.into(), detail.into(), false, p));
        if matches!(scene.layer, Layer::Choices | Layer::Monitor) {
            body = body.child(row().child(self.orb_pick_button(cx)));
        }
        body
    }

    pub(super) fn orb_home_actions(&self, p: Palette, cx: &Context<Self>) -> Div {
        let mut links = row()
            .w_full()
            .gap(px(10.))
            .justify_between()
            .flex_shrink_0();
        links = links.child(probe(
            "coach-home",
            link("coach-home", "从空白项目练习", p)
                .on_click(cx.listener(|s, _, w, cx| s.coach_home(w, cx))),
        ));
        if self.can_use_my_files() {
            links = links.child(probe(
                "coach-personal",
                link("coach-personal", "用我的文件", p).on_click(
                    cx.listener(|s, _, w, cx| s.coach_choose_path(Track::Personal, w, cx)),
                ),
            ));
        } else if let Some(caption) = self
            .prefs
            .lessons
            .get(self.pid())
            .and_then(CourseHistory::caption)
            && !self.coach.visible()
        {
            links = links.child(probe(
                "coach-resume",
                link("coach-resume", clip(&caption, 12), p)
                    .on_click(cx.listener(|s, _, w, cx| s.coach_resume(w, cx))),
            ));
        }
        links
    }

    pub(super) fn lesson_file(&self, cx: &Context<Self>) -> Option<Div> {
        let course = self.coach.active_course()?;
        if self.coach.import_lesson(self.pid()) != Some(course)
            || self.import.active
            || !self.ws.corpus.is_empty()
        {
            return None;
        }
        Some(probe(
            "coach-source",
            ActionButton::new(
                "coach-source",
                "打开练习 CSV",
                cx.listener(move |s, _, w, cx| {
                    if s.coach_can_act() {
                        s.coach_preview(course, w, cx);
                    }
                }),
            )
            .small()
            .style(ButtonStyle::Tinted)
            .icon(Icon::FileText)
            .disabled(!self.coach_can_act()),
        ))
    }
}
