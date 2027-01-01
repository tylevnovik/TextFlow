//! A first visit to the actual workbench. Only the coach owns this cursor.
//! Looking around does not activate a project, select a page or consume the
//! on-demand tours. Leaving the tour never submits a form.
use super::*;
use overview::tutorial::probe;

mod case;
pub(super) mod light;
mod motion;
mod reading;
mod surface;
mod welcome;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct Tour {
    step: usize,
    tool: Option<usize>,
    instant: bool,
    revisiting: bool,
}

#[derive(Clone, Copy)]
enum Anchor {
    Page(Page),
    Control(&'static str),
    None,
}
impl Anchor {
    fn subject(self) -> Option<Subject> {
        match self {
            Self::Page(page) => Some(Subject::Page(page)),
            Self::Control(id) => Some(Subject::Control(id.into())),
            Self::None => None,
        }
    }
}
struct Slide {
    anchor: Anchor,
    label: &'static str,
    title: &'static str,
    sentence: &'static str,
}
impl Slide {
    const fn explain(
        anchor: Anchor,
        label: &'static str,
        title: &'static str,
        sentence: &'static str,
    ) -> Self {
        Self {
            anchor,
            label,
            title,
            sentence,
        }
    }
}

// A reader should understand the workbench before choosing any sample.
const START: &[Slide] = &[
    Slide::explain(
        Anchor::None,
        "欢迎使用",
        "TextFlow Studio",
        "你可以在这里整理和分析大量文字。\n比如，从几百条课程反馈里找出学生经常提到的话题。",
    ),
    Slide::explain(
        Anchor::None,
        "认识 TextFlow",
        "按你定的顺序处理文字",
        "Text 指你要分析的文字。Flow 在这里指处理流程，也就是先做什么、再做什么。\n比如，老师想了解这学期的课程反馈，就要先挑出本学期的回答，再统计大家常用的词。这样才不会把往年的回答也算进去。",
    ),
    Slide::explain(
        Anchor::None,
        "认识 Studio",
        "在同一个工作台上整理和分析文字",
        "Studio 的意思是工作室。在这个文本分析工作台上，你可以保存原文、安排处理步骤，还能从结果表回到原文，看看学生具体说了什么。\n下学期有了新的反馈，还可以用保存下来的流程再做一次分析。",
    ),
    Slide::explain(
        Anchor::None,
        "能用的材料",
        "新闻、访谈和问卷回答都是文本",
        "这里说的“文本”，就是你想分析的文字。它可以长达一本书，也可以短到只有一条商品评论。\n你可以直接输入文字，也可以导入文本文档或表格。录音和扫描件需要先转成文字。",
    ),
    Slide::explain(
        Anchor::None,
        "整理文字",
        "把全名和简称合在一起统计",
        "查阅论文时，你可能会看到“北京大学”和“北大”两种写法。如果只查全名，就会漏掉用简称的文章。\n你可以把两种写法列在一张词表里，告诉软件统计时把它们算在一起。原文仍然保留原来的写法。",
    ),
    Slide::explain(
        Anchor::None,
        "分析文字",
        "先把相近的意见归到一起",
        "回到那几百条课程反馈。学生的说法各不相同，逐条读完，很难记住哪些意见最常见。\nTextFlow 可以提取能概括内容的关键词，也能在你的电脑上把意思相近的回答分成几组。老师可以逐组读原话，整理需要改进的地方。",
    ),
    Slide::explain(
        Anchor::None,
        "核对结果",
        "读过原文，才知道数字代表什么",
        "做产品调研时，你可能发现很多评论都提到了电池。有人在夸续航，也有人在抱怨充电太慢。单看次数分不清这两种意见。\n你可以找出相关评论，核实用户的意思，再把表格或图表导出来写报告。研究人员整理文献时，也可以这样核对原文。",
    ),
    Slide::explain(
        Anchor::Page(Page::Projects),
        "全部项目",
        "每个项目单独保存一批资料",
        "左边是工作台的导航栏。“全部项目”列出了这个工作区里的项目。工作区是这台电脑上存放项目的地方。\n每个项目都有自己的原文、处理步骤和结果。分析另一批资料时，新建一个项目就不会把两批内容混在一起。",
    ),
    Slide::explain(
        Anchor::Page(Page::Corpus),
        "语料库",
        "打开项目后，先把原文放进语料库",
        "用来分析的文字叫作“语料”。“语料库”存放当前项目的所有原文，你可以在这里添加文件、检查内容。\n如果只想先看看这批文章常用哪些词，在语料库里就能做一次“快速统计”。",
    ),
    Slide::explain(
        Anchor::Page(Page::Workflow),
        "工作流",
        "想重复做同一套分析，就保存工作流",
        "“工作流”把处理文字的步骤画在一张图上。每个方框代表一步操作，叫作节点。连线表示上一步的结果要交给哪一步。\n例如，先把论文里的机构名称统一，再统计各家机构出现的次数。只想临时查一个词，可以直接用快速统计。",
    ),
    Slide::explain(
        Anchor::Page(Page::Results),
        "分析结果",
        "在这里看结果，也能回到原文",
        "无论用快速统计，还是运行工作流，结果都会显示在这里。表格里选中一个词，可以查到它在原文里出现的位置。\n快速统计的表格是临时的，要留存就先导出。运行工作流会在项目中留下记录，以后可以再打开。",
    ),
    Slide::explain(
        Anchor::None,
        "亲手试一遍",
        "从法条里找出不同的退货条件",
        "商品有质量问题时退货，和网购后改变主意退货，适用的条件可能不同。我们要找出相关条文，逐条比较。\n这次用《消费者权益保护法》2013 年修正本。我们会新建一个空项目，导入法条，查找“退货”，核对原文，再导出统计表。",
    ),
];
const TOOLS: &[Slide] = &[
    Slide::explain(
        Anchor::Page(Page::History),
        "运行记录",
        "查清一张表是怎样算出来的",
        "每次运行工作流，这里都会留下当时的设置和结果。结果有变化时，可以回来核对当时选了哪些文档、用了哪些规则。\n“快速统计”只提供临时结果。想保留这张表，请在离开前点“导出统计”。",
    ),
    Slide::explain(
        Anchor::Page(Page::Overview),
        "项目概览",
        "核对当前打开的是哪一批资料",
        "这里显示项目名称、文档数量和最近的运行情况。\n导入资料后，先把文档数量和原文件的记录数对一遍，再开始分析。",
    ),
    Slide::explain(
        Anchor::Page(Page::Dictionary),
        "词表中心",
        "给专业用语指定统一的处理方法",
        "词表是一份用词清单。比如，把“轨道交通”加入短语表，就可以要求软件把这四个字当作一个完整的词。\n分析时启用这张词表，再检查几个原句，看“轨道交通”有没有被拆开。",
    ),
    Slide::explain(
        Anchor::Page(Page::Reviews),
        "复核队列",
        "把需要细读的结果留到稍后处理",
        "浏览结果时，可以把拿不准的条目放进复核队列。\n在这里逐条查看原文和证据，记下判断。回到项目时，你就知道哪些还需要检查。",
    ),
    Slide::explain(
        Anchor::Page(Page::Experiments),
        "对照实验",
        "检查一条规则改变了哪些结果",
        "比如，先保留所有出现过的词，再改成只保留出现过三次以上的词。把两次结果放在一起，就能看出哪些词被排除了。\n比较时尽量保持其他设置不变，才容易判断差别来自哪一步。",
    ),
    Slide::explain(
        Anchor::Control("resource-open"),
        "资源监控",
        "分析大批资料前，先看电脑还有多少余量",
        "这里会显示处理器和内存的使用情况。内存是电脑临时放置正在处理的数据的地方。\n运行大批资料前，可以对照预计用量和可用内存，决定是否先试一小批。",
    ),
    Slide::explain(
        Anchor::Page(Page::Models),
        "模型中心",
        "查看哪些语言模型可以在本机使用",
        "用语言模型按意思查找资料，即使你输入的词和原文里的用词不同，也可能找到相关段落。\n这里列出了这台电脑上可以使用的模型。只想统计一个词出现多少次，可以直接分析，无需配置模型。",
    ),
    Slide::explain(
        Anchor::Page(Page::Settings),
        "设置",
        "调整外观和动画",
        "可以在这里切换浅色、深色外观，或关闭玻璃效果。\n如果希望直接看到完整内容，请在“外观与交互”里减弱界面动效。",
    ),
    Slide::explain(
        Anchor::Control("guide-open"),
        "使用指南",
        "需要完整步骤时，按 F1",
        "离线使用指南可以按关键词搜索，还能查每个选项的作用。\n按 F2 可以查看当前页面的操作说明。关掉指南后，你会回到刚才的工作位置。",
    ),
];
impl Tour {
    fn slides(self) -> &'static [Slide] {
        if self.tool.is_some() { TOOLS } else { START }
    }
    fn index(self) -> usize {
        self.tool.unwrap_or(self.step)
    }
    fn slide(self) -> &'static Slide {
        &self.slides()[self.index()]
    }
    fn on_workbench(self) -> bool {
        !matches!(self.slide().anchor, Anchor::None)
    }
    fn ready(self) -> bool {
        self.tool.is_none() && self.step + 1 == START.len()
    }
    fn back(&mut self) {
        if let Some(tool) = self.tool {
            self.tool = tool.checked_sub(1);
        } else {
            self.step = self.step.saturating_sub(1);
        }
    }
    fn forward(&mut self) {
        if let Some(tool) = self.tool {
            self.tool = (tool + 1 < TOOLS.len()).then_some(tool + 1);
        } else if !self.ready() {
            self.step += 1;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Back,
    Next,
    Tools,
    Return,
    Dismiss,
    Case,
    Pace,
}

pub(super) struct Buttons {
    scope: FocusHandle,
    // A non-tabbable parent for each library control lets the dialog
    // resolve Return/Space without adding a second focus stop.
    actions: [FocusHandle; 7],
    reader: ScrollHandle,
}

impl Buttons {
    fn new(cx: &Context<Studio>) -> Self {
        Self {
            scope: cx.focus_handle().tab_stop(false),
            actions: std::array::from_fn(|_| cx.focus_handle().tab_stop(false)),
            reader: ScrollHandle::default(),
        }
    }
    fn focused(&self, w: &Window, cx: &App) -> Option<Action> {
        use self::Action::*;
        [Back, Next, Tools, Return, Dismiss, Case, Pace]
            .into_iter()
            .find(|item| self.actions[*item as usize].contains_focused(w, cx))
    }
}

impl Studio {
    // Tab and Shift+Tab are bound by GPUI's root. Put focus in the same
    // native trap as a regular modal so they cannot reach the obscured page.
    pub(super) fn opening_focus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.speech.picker_focused(w, cx) {
            return;
        }
        let buttons = self
            .coach
            .opening_buttons
            .get_or_insert_with(|| Buttons::new(cx));
        if buttons.focused(w, cx).is_none() && !buttons.scope.is_focused(w) {
            w.focus(&buttons.scope, cx);
        }
    }
    #[cfg(feature = "capture")]
    pub(crate) fn opening_tools_focused(&self, w: &Window, cx: &App) -> bool {
        self.coach
            .opening_buttons
            .as_ref()
            .and_then(|b| b.focused(w, cx))
            == Some(Action::Tools)
    }
    pub(super) fn opening_link(&self, p: Palette, cx: &Context<Self>) -> Div {
        probe(
            "opening-replay",
            link("opening-replay", "开屏导览", p).on_click(cx.listener(|s, _, w, cx| {
                if s.orb_on_page() && s.orb_available() {
                    s.coach.opening = Some(Tour::default());
                    s.coach.orb.orientation.interrupt();
                    w.focus(&s.focus, cx);
                    cx.notify();
                }
            })),
        )
    }
    fn start_case_available(&self) -> bool {
        self.coach_can_act()
            && !self.import.active
            && self.analysis.quick.is_none()
            && !self.graph.dirty
            && !self.short_active()
            && !self.coach.lesson()
    }
    fn opening_action(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        let Some(mut tour) = self.coach.opening else {
            return;
        };
        tour.revisiting = matches!(action, Action::Back | Action::Return);
        match action {
            Action::Pace => {
                tour.instant = !tour.instant;
                // Keep the current page visible when going back to paced reading.
                tour.revisiting = true;
            }
            Action::Back => tour.back(),
            Action::Next => tour.forward(),
            Action::Tools if tour.ready() => tour.tool = Some(0),
            Action::Return => tour.tool = None,
            Action::Case if tour.ready() && self.start_case_available() => {
                self.coach.opening = None;
                self.prefs.welcome_seen = true;
                self.save_preferences(cx);
                self.coach_home(w, cx);
                self.request_lesson_project(short::Launch::Short, w, cx);
                if self.lesson_entry().is_some() && !cx.reduce_motion() {
                    self.coach.opening_exit = Some(gpui_liquid_glass::motion::now());
                }
                return;
            }
            Action::Dismiss | Action::Case => {
                self.coach.opening = None;
                self.coach_leave_courses(cx);
                self.orb_close(w, cx);
                w.focus(&self.focus, cx);
                return;
            }
            _ => return,
        }
        self.coach.opening = Some(tour);
        if let Some(buttons) = &self.coach.opening_buttons {
            if action != Action::Pace {
                reset(&buttons.reader);
            }
            w.focus(&buttons.scope, cx);
        }
        cx.notify();
    }
    pub(super) fn opening_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tour) = self.coach.opening else {
            return;
        };
        let key = e.keystroke.key.as_str();
        // The tour captures key events before the child picker can confirm a voice.
        if matches!(key, "up" | "down" | "home" | "end" | "enter" | "space")
            && self.speech.picker_focused(w, cx)
        {
            return;
        }
        let mods = e.keystroke.modifiers;
        if !mods.control
            && !mods.platform
            && !mods.alt
            && matches!(key, "up" | "down" | "home" | "end")
            && let Some(buttons) = &self.coach.opening_buttons
        {
            let handle = &buttons.reader;
            let max = handle.max_offset().y;
            let y = match key {
                "up" => handle.offset().y + px(72.),
                "down" => handle.offset().y - px(72.),
                "end" => -max,
                _ => px(0.),
            };
            handle.set_offset(point(px(0.), y.clamp(-max, px(0.))));
            cx.notify();
        } else if !e.is_held && !mods.control && !mods.platform && !mods.alt {
            if key == "escape" && self.speech.panel {
                self.speech.panel = false;
                cx.notify();
                cx.stop_propagation();
                w.prevent_default();
                return;
            }
            if matches!(key, "-" | "=" | "+") {
                let volume = self.prefs.voice.volume;
                self.set_volume(
                    if key == "-" {
                        volume.saturating_sub(5)
                    } else {
                        volume.saturating_add(5)
                    },
                    cx,
                );
                cx.stop_propagation();
                w.prevent_default();
                return;
            }
            if matches!(key, "m" | "r") {
                self.change_narration(key == "r", cx);
                cx.stop_propagation();
                w.prevent_default();
                return;
            }
            let buttons = self.coach.opening_buttons.as_ref();
            let action = match key {
                "escape" => Some(Action::Dismiss),
                "left" | "pageup" => Some(Action::Back),
                "right" | "pagedown" => Some(Action::Next),
                "tab" => {
                    if mods.shift {
                        w.focus_prev(cx);
                    } else {
                        w.focus_next(cx);
                    }
                    None
                }
                "enter" | "space" => Some(buttons.and_then(|b| b.focused(w, cx)).unwrap_or(
                    if tour.ready() {
                        Action::Case
                    } else {
                        Action::Next
                    },
                )),
                _ => None,
            };
            if let Some(action) = action {
                self.opening_action(action, w, cx);
            }
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    #[cfg(feature = "capture")]
    pub(crate) fn opening_copy(&self) -> Option<(&'static str, &'static str, &'static str)> {
        let slide = self.coach.opening?.slide();
        Some((slide.label, slide.title, slide.sentence))
    }

    #[cfg(feature = "capture")]
    pub(crate) fn opening_reading(&self) -> (bool, f32, f32) {
        let Some(controls) = self.coach.opening_buttons.as_ref() else {
            return (false, 0., 0.);
        };
        let handle = &controls.reader;
        (
            self.coach.opening.is_some_and(|t| t.instant),
            -handle.offset().y.as_f32(),
            handle.max_offset().y.as_f32(),
        )
    }

    #[cfg(feature = "capture")]
    pub(crate) fn opening_snapshot(&self) -> Option<(bool, usize, usize, Option<Subject>)> {
        self.coach.opening.map(|tour| {
            (
                tour.tool.is_some(),
                tour.index(),
                tour.slides().len(),
                tour.slide().anchor.subject(),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Anchor, Page, START, TOOLS, Tour};
    #[test]
    fn no_orphaned_tools_or_unexplained_pages() {
        for page in Page::ALL {
            assert_eq!(
                START
                    .iter()
                    .chain(TOOLS)
                    .filter(|slide| matches!(slide.anchor,Anchor::Page(p) if p == page))
                    .count(),
                1
            );
        }
        for slide in START.iter().chain(TOOLS) {
            assert!(slide.title.chars().count() <= 26, "{}", slide.title);
            assert!(!slide.title.contains(['？', '?']));
            for thought in slide.sentence.lines() {
                assert!(
                    thought.ends_with('。') && !thought.contains(['？', '?']),
                    "{thought}"
                );
            }
        }
        // The opening establishes what the product is for, in plain language.
        // Terminology tied to a field or a measurement belongs at that control.
        let first = START
            .iter()
            .position(|s| matches!(s.anchor, Anchor::Page(_)))
            .unwrap();
        assert!(first >= 6);
        assert!(
            START[..first]
                .iter()
                .all(|s| matches!(s.anchor, Anchor::None))
        );
        assert!(
            START[first..START.len() - 1]
                .iter()
                .all(|s| matches!(s.anchor, Anchor::Page(_)))
        );
        let intro = START[..first]
            .iter()
            .flat_map(|s| [s.title, s.sentence])
            .collect::<String>();
        for term in [
            "Text",
            "Flow",
            "Studio",
            "文字",
            "流程",
            "工作室",
            "工作台",
            "关键词",
            "原文",
        ] {
            assert!(intro.contains(term), "{term}");
        }
        for field in ["分篇", "字段映射", "元数据", "文档频次", "记录路径"] {
            assert!(!intro.contains(field), "{field}");
        }
    }
    #[test]
    fn every_path_back_from_the_optional_tour_returns_to_the_case() {
        let mut tour = Tour::default();
        tour.back();
        assert_eq!(tour.index(), 0);
        for _ in START {
            tour.forward();
        }
        assert!(tour.ready());
        tour.tool = Some(0);
        tour.back();
        assert!(tour.ready());
        tour.tool = Some(0);
        for (i, _) in TOOLS.iter().enumerate() {
            assert_eq!(tour.index(), i);
            tour.forward();
        }
        assert!(tour.ready());
    }
}
