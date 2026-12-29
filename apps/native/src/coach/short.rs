//! An opt-in warm-up which offers normal commands, with no automation of
//! confirmations. Only the project id survives restart. Temporary results
//! and unconfirmed previews can always be recreated from the original CSV.
use super::*;
use gpui_liquid_glass::{ActionButton, ButtonStyle};
use overview::tutorial::probe;
use std::sync::LazyLock;

const SAMPLE: &str = include_str!("../../../../resources/coach/short.csv");
static DIGEST: LazyLock<String> = LazyLock::new(|| import::fixture_digest(SAMPLE.as_bytes()));
const TABLE: &str = "frequency_table";

#[derive(Copy, Clone, PartialEq, Eq)]
pub(super) enum Launch {
    Short,
    Personal,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Next {
    Corpus,
    Preview,
    Import,
    Clear,
    Quick,
    Table,
    Read,
    Back,
    Finish,
    Leave,
    Wait,
}

struct Hint {
    action: Next,
    title: &'static str,
    copy: String,
    button: &'static str,
}

fn hint(action: Next, title: &'static str, copy: impl Into<String>, button: &'static str) -> Hint {
    Hint {
        action,
        title,
        copy: copy.into(),
        button,
    }
}

fn template(mut t: Value) -> Value {
    t["text_build"] =
        json!({"mode":"single_field","fields":["text"],"skip_empty":true,"delimiter":"\n"});
    t
}

fn sample<'a>(docs: impl Iterator<Item = &'a Value>) -> bool {
    docs.map(|d| (field(d, "doc_id"), field(d, "title"), field(d, "raw_text")))
        .eq(SAMPLE.lines().skip(1).filter_map(|line| {
            let (id, rest) = line.split_once(',')?;
            let (title, text) = rest.split_once(',')?;
            Some((id, title, text))
        }))
}

fn ready(draft: &corpus::Import) -> bool {
    let [src] = rows(&draft.preview["samples"]) else {
        return false;
    };
    draft.active
        && !draft.stale
        && draft.paths.len() == 1
        && src["reader"]["sha256"] == *DIGEST
        && src["count"] == 3
        && sample(rows(&src["examples"]).iter().map(|r| &r["mapped"]))
        && draft.confirmation().is_ok()
}

fn frequency(row: &Value) -> Option<String> {
    let term = field(row, "term").trim();
    let tf = row["tf"].as_u64()?;
    let df = row["df"].as_u64()?;
    if term.is_empty() || df == 0 || tf < df {
        return None;
    }
    Some(format!(
        "「{term}」出现 {tf} 次，涉及 {df} 条短评。同一条里重复出现也计次。选中别的词再查，数字会跟着变。"
    ))
}

impl Studio {
    pub(super) fn request_lesson_project(
        &mut self,
        kind: Launch,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.coach_can_act() {
            return;
        }
        if self.analysis.quick.is_some() || self.import.active || self.graph.dirty {
            self.notice
                .attention("请先按需导出临时统计并返回语料库，处理导入预览，保存或撤销流程修改。");
            cx.notify();
            return;
        }
        let (base, goal, note) = match kind {
            Launch::Short => (
                "三句交通短评",
                "哪个词出现最多？回原文看它表达了什么。",
                "只创建空项目。下一步先看三条短评，再由你确认导入。快速统计不写入运行记录。",
            ),
            Launch::Personal => (
                "我的资料",
                "用自己的文件做一次词频分析。",
                "只创建空项目。精灵将陪你导入自己的资料、检查正文、搭建流程和核对原文。示例与原来的结果都会保留在原项目。",
            ),
        };
        let used = |name: &str| self.ws.recent_projects.iter().any(|p| p.name == name);
        let mut name = base.to_owned();
        for index in 2.. {
            if !used(&name) {
                break;
            }
            name = format!("{base} {index}");
        }
        self.show(
            Form::new(
                base,
                vec![
                    Item::line("name", "项目名称", name).required(),
                    Item::note("练习目标", goal),
                ],
            )
            .detail(note)
            .commit("创建项目", move |s, v, w, cx| {
                s.coach.launch = Some(kind);
                s.coach_leave_courses(cx);
                s.send(
                    Op::CreateProject,
                    json!({"name":field(&v,"name").trim(),"description":goal,"empty":true}),
                    w,
                    cx,
                );
                Ok(())
            }),
            w,
            cx,
        );
    }

    pub(super) fn short_active(&self) -> bool {
        self.ready
            && self.prefs.short_lessons.contains(self.pid())
            && self.coach.book.is_none()
            && matches!(self.page, Page::Corpus | Page::Overview | Page::Results)
            && self.graph.draft.nodes.is_empty()
            && self.project().is_some_and(|p| p.run_history.is_empty())
    }

    fn short_hint(&self) -> Hint {
        use Next::*;
        if self.busy.is_some() || self.grid.job.is_some() || self.analysis.loading.is_some() {
            return hint(Wait, "正在准备短练习", "等这一项完成后再继续。", "请稍候");
        }
        if self.page == Page::Overview {
            return hint(
                Corpus,
                "继续看三句短评",
                "文档保存在项目中。上次的临时统计可以用同样的参数重新生成。",
                "回语料库",
            );
        }
        if self.import.active && self.ws.corpus.is_empty() && ready(&self.import) {
            return hint(
                Import,
                "2/5 · 这三句都读对了吗？",
                "一行是一条短评，正文来自 text 列。注意第一条里「换乘」出现了两次。滚动预览，核对三条后确认写入项目。",
                "确认导入",
            );
        }
        if !self.import.active && self.ws.corpus.is_empty() && self.page == Page::Corpus {
            return hint(
                Preview,
                "1/5 · 哪个词出现得最多？",
                "项目还没有文档。先打开自带的 short.csv，看看一行短评怎样变成一篇文档。",
                "预览三句短评",
            );
        }
        if self.import.active
            || !self.project().is_some_and(|p| {
                p.source_files.len() == 1 && p.source_files[0]["sha256"] == *DIGEST
            })
            || !sample(self.ws.corpus.iter())
        {
            return hint(
                Leave,
                "已经换了资料",
                "请自行核对当前文档或预览。结束短练习会保留现有资料，不代你确认导入。",
                "退出短练习",
            );
        }
        if self.page == Page::Corpus && self.grid.items.visible.len() != 3 && !self.query.is_empty()
        {
            return hint(
                Clear,
                "有短评被隐藏了",
                "快速统计只用筛选出的文档。清空搜索，就能把三条都算进去。",
                "清空搜索",
            );
        }
        if self.page == Page::Corpus {
            return hint(
                Quick,
                "3/5 · 数一数每个词",
                "点「快速统计」，保留默认设置，再点表单里的「开始统计」。这次只做临时分析，离开结果页前可导出。",
                "快速统计",
            );
        }
        let Some(meta) = &self.analysis.quick else {
            return hint(
                Corpus,
                "回到短评",
                "临时统计已关闭。回到语料库可以再算一次。",
                "回语料库",
            );
        };
        if self.analysis.key == TABLE
            && let Some(reader) = &self.analysis.evidence
        {
            let data = &reader.data;
            let term = &data.target.term;
            let note = if term == "换乘" && data.documents.len() == 2 {
                "一条说快，一条说等很久。高频只说明大家提得多。"
            } else {
                "读一读命中词前后的内容，再判断作者的意思。"
            };
            return hint(
                Finish,
                "5/5 · 看原句，再下结论",
                format!(
                    "「{term}」命中 {} 次，共 {} 条。{note} 按 Esc 回词频表后可导出或转为流程草稿。",
                    data.occurrences,
                    data.documents.len()
                ),
                "完成短练习",
            );
        }
        if meta["result_counts"][TABLE].as_u64().unwrap_or(0) == 0 {
            if meta["doc_ids"].is_array() {
                return hint(
                    Quick,
                    "这次没有保留下词",
                    "点「继续调整」检查最低词频和最小词长。只有单字时可试「用词长 1 重试」。",
                    "继续调整",
                );
            }
            return hint(
                Back,
                "这次没有保留下词",
                "可先导出临时结果。返回后用默认的最小词长 2、最低词频 1 重新统计。",
                "回语料库",
            );
        }
        if self.analysis.key != TABLE {
            return hint(
                Table,
                "4/5 · 看词频",
                "先切换到词频表。一行代表一个词，可同时看到出现次数和涉及的文档篇数。",
                "看词频表",
            );
        }
        if let Some(copy) = self.selected().as_deref().and_then(frequency)
            && self.evidence_target().is_some()
        {
            return hint(Read, "4/5 · 次数和篇数有什么区别？", copy, "查原文");
        }
        if !self.query.is_empty() && self.grid.items.visible.is_empty() {
            return hint(
                Clear,
                "没搜到这个词",
                "清空搜索，再从表格里挑一个词查原文。",
                "清空搜索",
            );
        }
        hint(
            Wait,
            "4/5 · 选一个词",
            "在词频表里点一行，看看它出现几次，涉及几条短评。",
            "先点一行",
        )
    }

    fn short_do(&mut self, action: Next, w: &mut Window, cx: &mut Context<Self>) {
        if !self.short_active()
            || !self.coach_can_act()
            || (action != Next::Leave && self.short_hint().action != action)
        {
            return;
        }
        match action {
            Next::Corpus => self.go(Page::Corpus, w, cx),
            Next::Preview => {
                let Some(dir) = crate::files::examples() else {
                    self.notice
                        .attention("找不到示例目录，请检查程序包中的 resources/coach。");
                    cx.notify();
                    return;
                };
                let Some(project) = self.project() else {
                    return;
                };
                if let Err(e) = self.preview_sources(
                    vec![dir.join("short.csv")],
                    template(project.import_template.clone()),
                    w,
                    cx,
                ) {
                    self.notice.attention(e.to_string());
                    cx.notify();
                }
            }
            Next::Import => self.confirm_import(w, cx),
            Next::Clear => self.clear_query(w, cx),
            Next::Quick => self.quick_form(w, cx),
            Next::Table => self.choose_result(TABLE.to_owned(), w, cx),
            Next::Read => self.open_evidence(w, cx),
            Next::Back => self.back_to_corpus(w, cx),
            Next::Wait => {}
            Next::Finish | Next::Leave => {
                let id = self.pid().to_owned();
                self.prefs.short_lessons.remove(&id);
                self.save_preferences(cx);
                self.orb_follow();
                w.focus(&self.focus, cx);
                cx.notify();
            }
        }
    }

    pub(super) fn short_body(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Hint {
            action,
            title,
            copy,
            button,
        } = self.short_hint();
        let busy = !self.coach_can_act();
        col()
            .w_full()
            .min_w_0()
            .gap(px(10.))
            .child(self.orb_copy(title.into(), copy, action == Next::Leave, p))
            .child(
                row()
                    .w_full()
                    .gap(px(6.))
                    .when(action != Next::Leave && action != Next::Finish, |row| {
                        row.child(probe(
                            "short-leave",
                            link("short-leave", "退出短练习", p).on_click(
                                cx.listener(|s, _, w, cx| s.short_do(Next::Leave, w, cx)),
                            ),
                        ))
                    })
                    .child(gap())
                    .child(probe(
                        "short-do",
                        ActionButton::new(
                            "short-do",
                            button,
                            cx.listener(move |s, _, w, cx| s.short_do(action, w, cx)),
                        )
                        .small()
                        .style(ButtonStyle::Filled)
                        .disabled(busy || action == Next::Wait),
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, Op, PathBuf, Value, corpus, frequency, json, ready, template};
    use crate::engine::Session;

    #[test]
    fn preview_requires_three_unmodified_comments_and_a_matching_digest() -> anyhow::Result<()> {
        let resources = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources");
        let blank: Value = serde_json::from_str(include_str!(
            "../../../../resources/bundled_sample_workspace/blank/project.json"
        ))?;
        let mut draft = corpus::Import {
            active: true,
            paths: vec![resources.join("coach/short.csv")],
            template: template(blank["import_template"].clone()),
            ..Default::default()
        };
        let mut reader = Session::new(Config {
            workspace: PathBuf::new(),
            resources,
        });
        draft.preview = reader.call(
            Op::InspectSources,
            &json!({"file_paths":draft.paths,"import_template":draft.template,"interactive":true}),
            |_| {},
        )?;
        assert!(ready(&draft), "{}", draft.preview);
        draft.preview["samples"][0]["examples"][2]["mapped"]["raw_text"] = json!("不同");
        assert!(!ready(&draft));
        draft.preview["samples"][0]["examples"][2]["mapped"]["raw_text"] = json!("车站标识清楚。");
        draft.preview["samples"][0]["reader"]["sha256"] = json!("another");
        assert!(!ready(&draft));
        Ok(())
    }
    #[test]
    fn explanation_uses_actual_selected_row() {
        assert!(
            frequency(&json!({"term":"换乘","tf":3,"df":2}))
                .unwrap()
                .contains("「换乘」出现 3 次，涉及 2 条")
        );
        assert!(
            frequency(&json!({"term":"车站","tf":1,"df":1}))
                .unwrap()
                .contains("「车站」出现 1 次，涉及 1 条")
        );
        assert!(frequency(&json!({"term":"车站","tf":1,"df":2})).is_none());
    }
}
