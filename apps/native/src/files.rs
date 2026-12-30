//! Shared, platform-independent file dialogs. The only owner of a request is the
//! open sheet. Abandoned reads cannot deliver paths to a later request.
use super::*;
use gpui_liquid_glass::gpui::component::input::InputEvent;
use std::{path::Path, rc::Rc};

mod listing;
pub(crate) use listing::examples;
mod view;
use listing::{Entry, Place, Request, Response};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Corpus,
    Table,
    Project,
    Migration,
    Dictionary,
    Plugin,
    Model,
    Accelerator,
    ModelRoot,
    Save,
}

impl Kind {
    pub(crate) fn caption(self) -> &'static str {
        match self {
            Self::Corpus => "导入语料",
            Self::Table => "选择数据表",
            Self::Project => "导入项目包",
            Self::Migration => "选择旧项目",
            Self::Dictionary => "导入词表",
            Self::Plugin => "检查本地插件",
            Self::Model => "选择模型目录中的文件",
            Self::Accelerator => "选择一个 NuGet 包",
            Self::ModelRoot => "选择用户模型库",
            Self::Save => "另存为",
        }
    }
    fn filter(self) -> &'static str {
        match self {
            Self::Corpus => "TXT、CSV、TSV、Excel、JSON、JSONL",
            Self::Table => "CSV、TSV、Excel、JSON、JSONL",
            Self::Project => "TextFlow 项目包  ·  .tfproj",
            Self::Migration => "project.json、.tfproj、.zip",
            Self::Dictionary => "JSON 词表",
            Self::Plugin => "WebAssembly  ·  .wasm",
            Self::Accelerator => "NuGet  ·  .nupkg",
            Self::Model => "所有文件",
            Self::ModelRoot => "仅显示文件夹",
            Self::Save => "",
        }
    }
    fn accepts(self, path: &Path) -> bool {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match self {
            Self::Table => matches!(
                ext.as_str(),
                "csv" | "tsv" | "xlsx" | "xls" | "json" | "jsonl"
            ),
            Self::Corpus => matches!(
                ext.as_str(),
                "txt" | "csv" | "tsv" | "xls" | "xlsx" | "json" | "jsonl"
            ),
            Self::Project => ext == "tfproj",
            Self::Migration => {
                matches!(ext.as_str(), "tfproj" | "zip")
                    || path
                        .file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case("project.json"))
            }
            Self::Dictionary => ext == "json",
            Self::Plugin => ext == "wasm",
            Self::Accelerator => ext == "nupkg",
            Self::ModelRoot => false,
            Self::Model | Self::Save => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Open { multiple: bool },
    Folder,
    Save,
}

#[derive(Clone, Copy)]
enum FileOp {
    Cancel,
    Back,
    Up,
    Refresh,
    Address,
    Place(usize),
    Pick {
        index: usize,
        extend: bool,
        range: bool,
        open: bool,
    },
    NewFolder,
    CancelCreate,
    Accept,
    ClearSearch,
}

type Accept = Box<dyn FnOnce(&mut Studio, Vec<PathBuf>, bool, &mut Window, &mut Context<Studio>)>;

enum Issue {
    Location(String),
    Name(String),
}

pub(crate) struct Browser {
    kind: Kind,
    title: &'static str,
    filter: &'static str,
    mode: Mode,
    folder: PathBuf,
    places: Vec<Place>,
    history: Vec<PathBuf>,
    items: Vec<Entry>,
    visible: Vec<usize>,
    selected: Vec<PathBuf>,
    cursor: Option<usize>,
    anchor: Option<usize>,
    busy: bool,
    loaded: bool,
    error: Option<Issue>,
    address: Entity<InputState>,
    query: Entity<InputState>,
    search: String,
    name: Entity<InputState>,
    suggested: String,
    creating: bool,
    new_folder: Entity<InputState>,
    scroll: UniformListScrollHandle,
    places_scroll: ScrollHandle,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    ticket: Rc<()>,
    accept: Accept,
}

impl Browser {
    pub(crate) fn kind(&self) -> Kind {
        self.kind
    }
    pub(crate) fn creating_folder(&self) -> bool {
        self.creating
    }
    pub(crate) fn restore_focus(&self, prior: Option<&FocusHandle>, w: &mut Window, cx: &mut App) {
        let input = [&self.address, &self.query, &self.name, &self.new_folder]
            .into_iter()
            .map(|v| v.focus_handle(cx))
            .find(|f| Some(f) == prior);
        if self.creating {
            w.focus(&self.new_folder.focus_handle(cx), cx);
        } else {
            w.focus(input.as_ref().unwrap_or(&self.focus), cx);
        }
    }

    pub(crate) fn at(&self, path: &Path) -> bool {
        self.folder == path
    }
    pub(crate) fn place_index(&self, path: &Path) -> Option<usize> {
        self.places.iter().position(|p| p.path == path)
    }
    pub(crate) fn file_index(&self, path: &Path) -> Option<usize> {
        self.visible
            .iter()
            .position(|&i| self.items[i].path == path)
    }
    pub(crate) fn picked(&self, path: &Path) -> bool {
        self.selected.len() == 1 && self.selected[0] == path
    }
    pub(crate) fn reading(&self) -> bool {
        self.busy
    }
    pub(crate) fn problem(&self) -> Option<&str> {
        match self.error.as_ref()? {
            Issue::Location(t) | Issue::Name(t) => Some(t),
        }
    }
    pub(crate) fn reveal(&self, i: usize) {
        self.scroll.scroll_to_item(i, ScrollStrategy::Nearest)
    }
    fn action_label(&self) -> &'static str {
        if self.creating {
            return "创建";
        }
        match self.mode {
            Mode::Open { .. } => "打开",
            Mode::Folder => "选择文件夹",
            Mode::Save => "保存",
        }
    }
    fn can_accept(&self, cx: &App) -> bool {
        if self.busy || !self.loaded {
            return false;
        }
        if self.creating {
            return !self.new_folder.read(cx).value().trim().is_empty();
        }
        match self.mode {
            Mode::Open { .. } => !self.selected.is_empty(),
            Mode::Folder => true,
            Mode::Save => !self.name.read(cx).value().trim().is_empty(),
        }
    }
    fn refilter(&mut self) {
        self.visible = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, e)| self.search.is_empty() || e.name.to_lowercase().contains(&self.search))
            .map(|(i, _)| i)
            .collect();
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }
    fn pick(
        &mut self,
        index: usize,
        extend: bool,
        range: bool,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) {
        let multiple = matches!(self.mode, Mode::Open { multiple: true });
        let entry = &self.items[self.visible[index]];
        self.cursor = Some(index);
        self.error = None;
        if multiple && range {
            let anchor = self.anchor.unwrap_or(index);
            if !extend {
                self.selected.clear()
            }
            for &i in &self.visible[anchor.min(index)..=anchor.max(index)] {
                let entry = &self.items[i];
                if !entry.folder && (!extend || !self.selected.contains(&entry.path)) {
                    self.selected.push(entry.path.clone());
                }
            }
        } else {
            self.anchor = Some(index);
            if multiple && extend {
                if let Some(i) = self.selected.iter().position(|p| p == &entry.path) {
                    self.selected.remove(i);
                } else {
                    self.selected.push(entry.path.clone())
                }
            } else {
                self.selected = vec![entry.path.clone()];
            }
        }
        if self.mode == Mode::Save {
            self.name
                .update(cx, |input, cx| input.set_value(entry.name.clone(), w, cx));
        }
        w.focus(&self.focus, cx);
    }
    fn accept_request(&self, cx: &App) -> Result<Request, String> {
        if self.creating {
            return Ok(Request::Create(listing::child(
                &self.folder,
                &self.new_folder.read(cx).value(),
            )?));
        }
        Ok(match self.mode {
            Mode::Open { .. } => Request::Open(self.selected.clone()),
            Mode::Folder => Request::Folder(self.folder.clone()),
            Mode::Save => Request::Save(listing::save_path(
                &self.folder,
                &self.name.read(cx).value(),
                &self.suggested,
            )?),
        })
    }
}

impl Studio {
    pub(crate) fn choose_files(
        &mut self,
        kind: Kind,
        accept: impl FnOnce(&mut Self, Vec<PathBuf>, &mut Window, &mut Context<Self>) + 'static,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.browse(
            kind,
            "",
            Box::new(move |s, p, _, w, cx| accept(s, p, w, cx)),
            w,
            cx,
        );
    }

    pub fn save_as(
        &mut self,
        name: &str,
        op: Op,
        mut data: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.browse(
            Kind::Save,
            name,
            Box::new(move |s, paths, exists, w, cx| {
                let path = &paths[0];
                data["path"] = json!(path);
                if exists {
                    data["replace_existing"] = true.into();
                    s.ask(
                        Question::new(
                            "替换已有文件？",
                            path.to_string_lossy().into_owned(),
                            "替换",
                        )
                        .destructive(),
                        shell::Confirm::Submit(op, data),
                        w,
                        cx,
                    );
                } else {
                    s.send(op, data, w, cx)
                }
            }),
            w,
            cx,
        );
    }

    fn browse(
        &mut self,
        kind: Kind,
        suggested: &str,
        accept: Accept,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.files.is_some() {
            return;
        }
        let mode = match kind {
            Kind::ModelRoot => Mode::Folder,
            Kind::Save => Mode::Save,
            _ => Mode::Open {
                multiple: kind == Kind::Corpus,
            },
        };
        let home = std::env::home_dir().unwrap_or_else(|| self.workspace_dir.clone());
        let samples = listing::examples();
        let folder = self
            .recent_folder
            .clone()
            .filter(|p| samples.as_ref() != Some(p) || kind == Kind::Corpus)
            .unwrap_or_else(|| home.clone());
        let address = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(folder.display().to_string())
                .placeholder("输入文件夹地址")
        });
        let query = cx.new(|cx| InputState::new(w, cx).placeholder("搜索当前文件夹"));
        let name = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(suggested.to_string())
                .placeholder("输入文件名")
        });
        let new_folder = cx.new(|cx| InputState::new(w, cx).placeholder("输入文件夹名"));
        cx.observe(&query, |s, input, cx| {
            let Some(b) = s.files.as_mut().filter(|b| b.query == input) else {
                return;
            };
            let search = input.read(cx).value().trim().to_lowercase();
            if b.search != search {
                b.search = search;
                b.refilter();
                cx.notify();
            }
        })
        .detach();
        for field in [&name, &new_folder] {
            cx.subscribe(field, |s, field, event, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(b) = &mut s.files
                    && (b.name == field || b.new_folder == field)
                {
                    if matches!(b.error, Some(Issue::Name(_))) {
                        b.error = None;
                    }
                    cx.notify();
                }
            })
            .detach();
        }
        let focus = cx.focus_handle();
        let previous = w.focused(cx);
        w.focus(&focus, cx);
        self.files = Some(Browser {
            kind,
            title: kind.caption(),
            filter: match (
                kind,
                Path::new(suggested).extension().and_then(|e| e.to_str()),
            ) {
                (Kind::Save, Some("tfproj")) => Kind::Project.filter(),
                (Kind::Save, Some("json")) => Kind::Dictionary.filter(),
                _ => kind.filter(),
            },
            mode,
            folder: folder.clone(),
            places: listing::places(home, samples.filter(|_| kind == Kind::Corpus)),
            items: vec![],
            visible: vec![],
            selected: vec![],
            cursor: None,
            anchor: None,
            busy: false,
            loaded: false,
            error: None,
            address,
            query,
            search: String::new(),
            name,
            suggested: suggested.to_owned(),
            creating: false,
            new_folder,
            scroll: UniformListScrollHandle::new(),
            places_scroll: ScrollHandle::new(),
            focus,
            previous,
            history: vec![],
            ticket: Rc::new(()),
            accept,
        });
        self.read_browser(Request::Browse(folder), w, cx);
    }

    fn read_browser(&mut self, request: Request, w: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = &mut self.files else { return };
        // The button initiating a read can disappear or become disabled. Keep
        // Escape routed to the sheet throughout the asynchronous operation.
        w.focus(&b.focus, cx);
        b.busy = true;
        b.error = None;
        b.ticket = Rc::new(());
        let ticket = b.ticket.clone();
        let kind = b.kind;
        let naming = matches!(request, Request::Create(_) | Request::Save(_));
        cx.notify();
        cx.spawn_in(w, async move |view, cx| {
            let result = cx
                .background_spawn(async move { listing::execute(request, kind) })
                .await;
            let _ = view.update_in(cx, move |s, w, cx| {
                let Some(b) = s.files.as_mut().filter(|b| Rc::ptr_eq(&b.ticket, &ticket)) else {
                    return;
                };
                b.busy = false;
                match result {
                    Ok(Response::Listed {
                        folder,
                        items,
                        file,
                        back,
                    }) => {
                        if folder != b.folder {
                            if back {
                                b.history.pop();
                            } else if b.loaded {
                                b.history.push(b.folder.clone());
                            }
                        }
                        b.folder = folder;
                        b.loaded = true;
                        b.creating = false;
                        b.items = items;
                        b.address.update(cx, |i, cx| {
                            i.set_value(b.folder.display().to_string(), w, cx)
                        });
                        b.query.update(cx, |i, cx| i.set_value("", w, cx));
                        b.search.clear();
                        b.refilter();
                        w.focus(&b.focus, cx);
                        if let Some(file) = file {
                            if let Some(index) = b.file_index(&file) {
                                b.pick(index, false, false, w, cx);
                                b.reveal(index);
                            } else if b.mode == Mode::Save
                                && let Some(name) = file.file_name()
                            {
                                b.name.update(cx, |i, cx| {
                                    i.set_value(name.to_string_lossy().into_owned(), w, cx)
                                });
                            } else {
                                b.error = Some(Issue::Location(
                                    "文件已移动或无法读取，请重新选择。".into(),
                                ))
                            }
                        }
                    }
                    Ok(Response::Chosen(paths, exists)) => {
                        let b = s.files.take().unwrap();
                        s.recent_folder = Some(b.folder);
                        w.focus(b.previous.as_ref().unwrap_or(&s.focus), cx);
                        (b.accept)(s, paths, exists, w, cx);
                    }
                    Err(message) => {
                        b.error = Some(if naming {
                            Issue::Name(message)
                        } else {
                            Issue::Location(message)
                        })
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn file_action(&mut self, op: FileOp, w: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = &mut self.files else { return };
        if b.creating && !matches!(op, FileOp::Cancel | FileOp::CancelCreate | FileOp::Accept) {
            return;
        }
        cx.notify();
        let request = match op {
            FileOp::Cancel => {
                w.focus(b.previous.as_ref().unwrap_or(&self.focus), cx);
                self.files = None;
                return;
            }
            FileOp::Back => {
                let Some(path) = b.history.last() else { return };
                Request::Back(path.clone())
            }
            FileOp::Up => {
                let Some(path) = b.folder.parent() else {
                    return;
                };
                Request::Browse(path.to_owned())
            }
            FileOp::Refresh => Request::Browse(b.folder.clone()),
            FileOp::Place(i) => {
                let Some(place) = b.places.get(i) else { return };
                Request::Browse(place.path.clone())
            }
            FileOp::Address => {
                let value = b.address.read(cx).value();
                let path = value.trim().trim_matches('"');
                if path.is_empty() {
                    return;
                }
                Request::Browse(b.folder.join(path))
            }
            _ if b.busy => return,
            FileOp::Pick {
                index,
                extend,
                range,
                open,
            } => {
                let Some(&i) = b.visible.get(index) else {
                    return;
                };
                let e = &b.items[i];
                if e.folder {
                    Request::Browse(e.path.clone())
                } else {
                    b.pick(index, extend, range, w, cx);
                    if !open {
                        return;
                    }
                    self.file_action(FileOp::Accept, w, cx);
                    return;
                }
            }
            FileOp::NewFolder => {
                if !b.loaded {
                    return;
                }
                b.creating = true;
                b.error = None;
                b.new_folder.update(cx, |input, cx| {
                    input.set_value("", w, cx);
                    input.focus(w, cx)
                });
                return;
            }
            FileOp::CancelCreate => {
                b.creating = false;
                b.error = None;
                w.focus(&b.focus, cx);
                return;
            }
            FileOp::ClearSearch => {
                b.query.update(cx, |input, cx| {
                    input.set_value("", w, cx);
                    input.focus(w, cx);
                });
                return;
            }
            FileOp::Accept => {
                if !b.can_accept(cx) {
                    return;
                }
                match b.accept_request(cx) {
                    Ok(request) => request,
                    Err(msg) => {
                        b.error = Some(Issue::Name(msg));
                        return;
                    }
                }
            }
        };
        self.read_browser(request, w, cx);
    }

    pub(crate) fn file_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = &mut self.files else { return };
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        let ctrl = m.control || m.platform;
        let address = b.address.focus_handle(cx).is_focused(w);
        let search = b.query.focus_handle(cx).is_focused(w);
        let list = b.focus.is_focused(w);
        let action = match key {
            "escape" => Some(if b.creating && !b.busy {
                FileOp::CancelCreate
            } else {
                FileOp::Cancel
            }),
            "enter" if address && !b.creating => Some(FileOp::Address),
            "enter" if b.creating || b.name.focus_handle(cx).is_focused(w) => Some(FileOp::Accept),
            _ if b.creating => return,
            "l" | "f" if ctrl => {
                let input = if key == "f" { &b.query } else { &b.address };
                input.update(cx, |v, cx| {
                    v.focus(w, cx);
                    v.select_all(w, cx)
                });
                None
            }
            "left" if m.alt => Some(FileOp::Back),
            "up" if m.alt => Some(FileOp::Up),
            "f5" => Some(FileOp::Refresh),
            _ if b.busy => return,
            "backspace" if list => Some(FileOp::Up),
            "a" if ctrl && list && b.kind == Kind::Corpus => {
                b.selected = b
                    .visible
                    .iter()
                    .map(|&i| &b.items[i])
                    .filter(|e| !e.folder)
                    .map(|e| e.path.clone())
                    .collect();
                None
            }
            "up" | "down" | "home" | "end"
                if (list || (search && matches!(key, "up" | "down"))) && !b.visible.is_empty() =>
            {
                let last = b.visible.len() - 1;
                let i = match key {
                    "home" => 0,
                    "end" => last,
                    "up" => b.cursor.map_or(last, |i| i.saturating_sub(1)),
                    _ => b.cursor.map_or(0, |i| (i + 1).min(last)),
                };
                b.cursor = Some(i);
                b.reveal(i);
                w.focus(&b.focus, cx);
                if !ctrl && !b.items[b.visible[i]].folder {
                    b.pick(i, false, m.shift, w, cx);
                }
                None
            }
            "enter" | "space"
                if list
                    && b.cursor.is_some()
                    && (key == "space" || b.items[b.visible[b.cursor.unwrap()]].folder) =>
            {
                Some(FileOp::Pick {
                    index: b.cursor.unwrap(),
                    extend: ctrl,
                    range: m.shift,
                    open: false,
                })
            }
            "enter" if list => Some(FileOp::Accept),
            _ => return,
        };
        if let Some(op) = action
            && !e.is_held
        {
            self.file_action(op, w, cx)
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
}
