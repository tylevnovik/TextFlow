//! The same browser, preview and editable mapping used for a user's own file.
use super::*;
use crate::files::{Browser, Kind};

const FILE: &str = "consumer.csv";

impl Studio {
    pub(in crate::coach) fn lesson_browser(&self) -> bool {
        self.files
            .as_ref()
            .is_some_and(|b| b.kind() == Kind::Corpus && !b.creating_folder())
            && self.short_active()
            && self.ws.corpus.is_empty()
            && self.page == Page::Corpus
            && !self.confirm.active()
            && self.monitor.panel.is_none()
            && self.find.is_none()
            && self.guide.is_none()
    }

    pub(super) fn observe_material(&mut self) {
        if !self.lesson_browser() || !self.coach.orb.expanded {
            self.coach.short_read.file_revealed = None;
            return;
        }
        let state = &mut self.coach.short_read;
        let Some(place) = state.place.get_or_insert_with(crate::files::examples) else {
            return;
        };
        let Some(browser) = self.files.as_ref().filter(|b| !b.reading() && b.at(place)) else {
            state.file_revealed = None;
            return;
        };
        let visible = browser.file_index(&place.join(FILE));
        if state.file_revealed != visible {
            state.file_revealed = visible;
            if let Some(i) = visible {
                browser.reveal(i);
            }
        }
    }

    pub(super) fn material_hint(&self, b: &Browser) -> Hint {
        let button = |id: String, title: &'static str, copy: &'static str| {
            Hint::new(Cue::Target(Subject::Control(id.into())), title, copy)
        };
        if b.reading() {
            return Hint::new(
                Cue::Wait,
                "正在读取文件夹",
                "等文件列表出现后，再选择要导入的文件。",
            );
        }
        let Some(dir) = self
            .coach
            .short_read
            .place
            .as_ref()
            .and_then(Option::as_ref)
        else {
            return Hint::control(
                "file-close",
                "找不到随软件提供的文件夹",
                "请关闭文件窗口，检查程序目录下的 resources/coach 文件夹中是否有 consumer.csv。",
            );
        };
        if !b.at(dir) {
            return match b.place_index(dir) {
                Some(i) => button(
                    format!("file-place-{i}"),
                    "先找到存放法条的文件夹",
                    "点左侧的「示例数据」。右侧会列出随软件提供的文件。以后用自己的资料时，在左边选你存放文件的位置。",
                ),
                None => Hint::control(
                    "file-close",
                    "这里没有列出示例数据",
                    "关闭这个窗口，找到程序目录下的 resources/coach 文件夹，把 consumer.csv 拖进语料库。",
                ),
            };
        }
        if b.problem().is_some() {
            return Hint::control(
                "file-refresh",
                "文件夹没有打开",
                "确认文件夹还在，点「刷新」重试。也可以取消后重新选择文件。",
            );
        }
        let file = dir.join(FILE);
        if b.picked(&file) {
            return Hint::control(
                "file-accept",
                "已选中 consumer.csv",
                "点「打开」查看预览。你可以先核对软件读到了哪些内容，确认后才会把它们存进项目。",
            );
        }
        match b.file_index(&file) {
            Some(i) => button(
                format!("file-entry-{i}"),
                "选中 consumer.csv",
                "CSV 是一种表格文件。请单击 consumer.csv 这一行，文件名旁边会出现对勾。",
            ),
            None => Hint::control(
                "file-refresh",
                "列表里没有 consumer.csv",
                "清空文件名搜索框，再点「刷新」。若仍找不到，请检查示例数据目录是否完整。",
            ),
        }
    }

    pub(super) fn mapping_hint(&self) -> Hint {
        if !self.coach.short_read.body_is_text {
            return Hint::new(Cue::Target(Subject::Field("body".into())),"只把法条原文作为正文",
                "选中「正文列与拼接顺序」里的全部内容，改成小写的 text。下方的标题和编号设置保持不变。").explain(Scene::Mapping);
        }
        Hint::new(
            Cue::Target(Subject::Action),
            "检查修改后的效果",
            "点「更新预览」回到导入页面。检查第一条的条号是否仍在标题里，正文是否从“为保护”开始。",
        )
        .explain(Scene::Mapping)
    }
}
