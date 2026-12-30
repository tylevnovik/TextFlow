//! On-demand explanations for the actual file browser. These read the
//! purpose of the picker, never the contents of the selected files.
use super::{StepCard, Studio, Subject, readable};
use crate::{
    coach::answers::Answer,
    files::{Browser, Kind},
};

pub(in crate::coach) fn scene(b: &Browser) -> &'static str {
    if b.creating_folder() {
        return "files-create";
    }
    match b.kind() {
        Kind::ModelRoot => "files-folder",
        Kind::Save => "files-save",
        _ => "files",
    }
}

pub(in crate::coach) fn home(b: &Browser) -> (&'static str, &'static str) {
    if b.creating_folder() {
        return (
            "新建文件夹",
            "在下方输入名称，点「创建」就会进入新文件夹。点「取消」可以回到刚才的位置。",
        );
    }
    let detail = match b.kind() {
        Kind::Corpus => {
            "单击文件夹进入。选中文件后点「打开」先看预览，确认导入才会写入项目。按住 Ctrl 或 Shift 可以多选。"
        }
        Kind::Table => {
            "选一张有列名的表，点「打开」先看行数和内容。确认前可以取消。保存快照后原文件可以移动，引用路径则每次都要核对原文件。"
        }
        Kind::Project => {
            "选中备份文件（.tfproj），点「打开」。要迁移旧版项目，请从旧项目导入入口操作。"
        }
        Kind::Migration => {
            "进入旧项目所在的文件夹，选择 project.json、项目包或 ZIP 归档。原项目只读。"
        }
        Kind::Dictionary => "选中要导入的 JSON 词表文件。左侧可以换目录，上方可以按文件名搜索。",
        Kind::Plugin => "选择本地的 .wasm 文件。检查文件只能确认格式，请只使用来源可信的插件。",
        Kind::Accelerator => "选择下载好的 .nupkg 文件，保留原文件名和扩展名。",
        Kind::Model => "进入存放模型的文件夹，选中其中一个文件，再点「打开」。",
        Kind::ModelRoot => {
            "进入准备存放模型的文件夹，核对地址，再点「选择文件夹」。这里仅显示文件夹。"
        }
        Kind::Save => {
            "先进入保存位置，在下方填写文件名，点「保存」。如果文件已存在，仍可以取消替换。"
        }
    };
    (b.kind().caption(), detail)
}

type Help = (&'static str, &'static str, &'static str);

fn explain(kind: Kind, creating: bool, id: &str) -> Option<Help> {
    Some(match id {
        "file-locations" => (
            "常用位置",
            "左边是桌面、下载等常用文件夹和磁盘。",
            "单击一个位置，右边就会列出里面的内容。",
        ),
        "file-address" | "file-go" => (
            "地址栏",
            "这里显示当前文件夹的路径。",
            "按 Ctrl+L 输入或粘贴路径，按 Enter 前往。",
        ),
        "file-up" => ("上一级", "回到当前文件夹所在的目录。", "也可以按 Alt+↑。"),
        "file-back" => ("返回", "返回上一个浏览过的位置。", "也可以按 Alt+←。"),
        "file-search" | "file-clear" => (
            "按名称搜索",
            "只筛选当前文件夹，不搜索子文件夹或正文。",
            "按 Ctrl+F 输入一段文件名，清空搜索可恢复列表。",
        ),
        "file-refresh" | "file-retry" => (
            "刷新",
            "重新读取当前文件夹中的内容。",
            "在其他窗口移动文件后，按 F5 更新列表。",
        ),
        "file-list" => match kind {
            Kind::Corpus => (
                "文件列表",
                "单击文件夹进入，单击文件选中。",
                "按住 Ctrl 逐个选择，按住 Shift 选一段。底部会显示已选数量。",
            ),
            Kind::ModelRoot => (
                "选择当前位置",
                "这里仅显示文件夹。",
                "单击进入目标目录。没有子文件夹时也可以选择当前位置。",
            ),
            Kind::Save => (
                "保存位置",
                "单击文件夹进入，点已有文件可沿用它的名称。",
                "要保留原件，请在下方换一个文件名。",
            ),
            _ => (
                "文件列表",
                "只列出文件夹和能在这里打开的文件。",
                "选中一个文件后点「打开」，或直接双击文件。",
            ),
        },
        "file-new-folder" => (
            "新建文件夹",
            "在当前目录创建一个子文件夹。",
            "输入名称并确认后，会进入刚建好的文件夹。",
        ),
        "file-new-folder-name" => (
            "文件夹名称",
            "只填新名称，位置由上方的地址栏决定。",
            "点「创建」完成，按 Esc 取消。",
        ),
        "file-name" => (
            "文件名",
            "这里决定新文件的名称。",
            "不填扩展名时会沿用建议的格式。",
        ),
        "file-accept" if creating => (
            "创建",
            "在当前目录新建文件夹并进入。",
            "这一步还不会保存文件。",
        ),
        "file-accept" => match kind {
            Kind::Save => (
                "保存",
                "按当前的路径和文件名保存。",
                "如果已有同名文件，确认替换前请再核对完整路径。",
            ),
            Kind::ModelRoot => (
                "选择文件夹",
                "选定地址栏所示的目录。",
                "请先确认这个目录能写入，且有足够空间。",
            ),
            Kind::Table => (
                "预览数据表",
                "查看前几行、列名和保存快照需要的空间。",
                "检查数字和标识列，确认选择后才写入项目。",
            ),
            Kind::Corpus => (
                "打开预览",
                "读取选中的文件，检查列名和样本文本。",
                "稍后在预览中确认导入，文档才会写入项目。",
            ),
            _ => (
                "打开",
                "使用当前选中的文件继续。",
                "按钮灰色时，先在列表里选一个符合要求的文件。",
            ),
        },
        "file-cancel" if creating => (
            "取消新建",
            "放弃还没有创建的文件夹。",
            "原位置和文件都保留。",
        ),
        "file-close" | "file-cancel" => (
            "取消选择",
            "关闭文件窗口，回到上一步。",
            "不会打开或保存选中的文件。",
        ),
        key if key.starts_with("file-place-") => return explain(kind, creating, "file-locations"),
        key if key.starts_with("file-entry-") => return explain(kind, creating, "file-list"),
        _ => return None,
    })
}

pub(in crate::coach) fn answer(b: &Browser, id: &str) -> Option<Answer> {
    let (title, what, how) = explain(b.kind(), b.creating_folder(), id)?;
    Some(Answer {
        title: title.into(),
        body: format!("{what}\n{how}"),
        next: None,
    })
}

pub(super) fn steps(s: &Studio) -> Vec<StepCard> {
    let Some(b) = s.files.as_ref() else {
        return Vec::new();
    };
    let ids: &[&str] = if b.creating_folder() {
        &["file-new-folder-name", "file-accept"]
    } else {
        &[
            "file-locations",
            "file-address",
            "file-search",
            "file-list",
            "file-name",
            "file-accept",
        ]
    };
    ids.iter()
        .filter_map(|&id| {
            let subject = Subject::Control(id.into());
            let (title, what, how) = explain(b.kind(), b.creating_folder(), id)?;
            readable(&s.coach.orb.targets, &subject).then(|| StepCard {
                subject,
                title: title.into(),
                what: what.into(),
                how: how.into(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn advice_matches_the_real_picker_and_never_describes_the_sheet_behind_it() {
        for (kind, title) in [
            (Kind::Corpus, "打开预览"),
            (Kind::Save, "保存"),
            (Kind::ModelRoot, "选择文件夹"),
            (Kind::Project, "打开"),
        ] {
            assert_eq!(explain(kind, false, "file-accept").unwrap().0, title);
            assert_eq!(explain(kind, true, "file-accept").unwrap().0, "创建");
            assert!(explain(kind, false, "file-entry-999").is_some());
            assert!(explain(kind, false, "form-commit").is_none());
        }
    }
}
