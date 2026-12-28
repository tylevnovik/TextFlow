//! Native, shared file browser. Directory reads and all decisions about paths
//! belong to Browser. Only the rows in the current viewport get GPUI elements.
use super::*;
use crate::overview::tutorial::probe;
use gpui_liquid_glass::{
    ActionButton, ActivityIndicator, ButtonStyle, ControlStyle, field_message,
    gpui::base::FocusTrapElement, surfaces::metrics,
};

pub(super) const FILE_ROW_HEIGHT: f32 = metrics::ROW;

fn file_size(bytes: u64) -> String {
    let mut size = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        if size < 1024. {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{size:.1} {unit}")
            };
        }
        size /= 1024.;
    }
    unreachable!("a file length fits in u64")
}

// Directories open on the first click. The second click might already
// land on another row in the new directory, so only activate a file that
// was selected on the first click and never open on a range/toggle gesture.
fn pick(index: usize, folder: bool, selected: bool, clicks: usize, m: Modifiers) -> Option<FileOp> {
    if folder && clicks > 1 {
        return None;
    }
    let extend = m.control || m.platform;
    Some(FileOp::Pick {
        index,
        extend,
        range: m.shift,
        open: folder || (clicks == 2 && selected && !extend && !m.shift),
    })
}

fn file_icon(item: &Entry, p: Palette) -> (Icon, u32) {
    if item.folder {
        return (Icon::Folder, p.blue);
    }
    let ext = item.path.extension().unwrap_or_default().to_string_lossy();
    match ext.to_ascii_lowercase().as_str() {
        "csv" | "tsv" | "xlsx" | "xls" => (Icon::FileSpreadsheet, teal(p)),
        "json" | "jsonl" | "html" | "wasm" => (Icon::FileCode, p.card[3]),
        "png" | "jpg" | "jpeg" => (Icon::FileImage, p.card[1]),
        "zip" | "tar" | "gz" => (Icon::FileArchive, p.amber),
        _ => (Icon::FileText, p.muted),
    }
}

fn action(id: &'static str, label: &'static str, op: FileOp, cx: &Context<Studio>) -> ActionButton {
    ActionButton::new(
        id,
        label,
        cx.listener(move |s, _, w, cx| s.file_action(op, w, cx)),
    )
    .small()
}

fn file_control(s: &Studio, id: &'static str, inner: impl IntoElement) -> Div {
    s.orb_mark(
        probe(id, inner).relative(),
        coach::Subject::Control(id.into()),
    )
}

impl Browser {
    fn heading(&self, s: &Studio, narrow: bool, p: Palette, cx: &Context<Studio>) -> Div {
        let title = col()
            .flex_1()
            .min_w_0()
            .child(bold(self.title, 17., p.ink).line_height(px(23.)).truncate())
            .when(!self.filter.is_empty(), |d| d.child(tiny(self.filter, p)));
        row()
            .w_full()
            .h(px(if narrow { 58. } else { 64. }))
            .px(px(17.))
            .flex_shrink_0()
            .gap(px(10.))
            .child(tag_icon(Icon::FolderOpen, p.blue, 34.))
            .child(title)
            .child(
                file_control(
                    s,
                    "file-search",
                    search_field(p, &self.query)
                        .aria_label("搜索当前文件夹")
                        .disabled(self.creating),
                )
                .w(px(if narrow { 196. } else { 241. })),
            )
            .child(file_control(
                s,
                "file-close",
                action("file-close", "关闭", FileOp::Cancel, cx)
                    .symbol_only(Icon::X)
                    .style(ButtonStyle::Gray),
            ))
    }

    fn locations(&self, s: &Studio, narrow: bool, p: Palette, cx: &Context<Studio>) -> Div {
        let mut rail = Tabs::new("file-location-tabs", col().w_full().gap(px(3.))).vertical();
        for (i, place) in self.places.iter().enumerate() {
            let id = format!("file-place-{i}");
            let active = self.folder == place.path;
            let path = place.path.display().to_string();
            let item = probe(
                id.clone(),
                row()
                    .w_full()
                    .h(px(metrics::ROW))
                    .px(px(10.))
                    .gap(px(9.))
                    .child(icon(place.icon, 17., p.blue))
                    .child(
                        text(
                            place.name.clone(),
                            13.5,
                            if active { p.blue } else { p.ink },
                        )
                        .flex_1()
                        .truncate()
                        .when(active, |t| t.font_weight(FontWeight::SEMIBOLD)),
                    ),
            )
            .id(("file-place", i))
            .relative()
            .w_full()
            .aria_label(place.name.clone())
            .rounded(p.radius(7., 18.))
            .tooltip(move |w, cx| Tooltip::new(path.clone()).build(w, cx));
            rail.item(
                active,
                s.orb_mark(item, coach::Subject::Control(id.into())),
                cx.listener(move |s, _, w, cx| s.file_action(FileOp::Place(i), w, cx)),
            );
        }
        col()
            .h_full()
            .w(px(if narrow { 148. } else { 180. }))
            .flex_shrink_0()
            .px(px(8.))
            .py(px(12.))
            .gap(px(8.))
            .child(
                file_control(
                    s,
                    "file-locations",
                    bold("位置", 12., p.muted)
                        .w_full()
                        .pl(px(10.))
                        .line_height(px(20.)),
                )
                .w_full(),
            )
            .child(scroll(
                "file-places",
                &self.places_scroll,
                div()
                    .w_full()
                    .pr(Scrollbar::width())
                    .child(rail.reveal_in(&self.places_scroll).disabled(self.creating)),
            ))
    }

    fn address_bar(&self, studio: &Studio, w: &Window, p: Palette, cx: &Context<Studio>) -> Div {
        let tool = |id, title, glyph, op, disabled| {
            file_control(
                studio,
                id,
                action(id, title, op, cx)
                    .symbol_only(glyph)
                    .style(ButtonStyle::Plain)
                    .disabled(self.creating || disabled),
            )
        };
        let editing = self.address.focus_handle(cx).is_focused(w);
        let address = Input::new(&self.address)
            .aria_label("文件夹地址，按 Enter 前往")
            .appearance(false)
            .h(px(33.))
            .text_size(px(13.))
            .rounded(p.radius(6., 16.))
            .px(px(11.))
            .bg(rgb(p.soft))
            .disabled(self.creating);
        // Keep the real input in the tab order. While it is idle show the
        // *end* of a long path, so the current folder is always identifiable.
        let address = div()
            .relative()
            .w_full()
            .h(px(33.))
            .child(address)
            .when(!editing, |d| {
                let path = self.address.read(cx).value().to_string();
                let input = self.address.clone();
                d.child(
                    row()
                        .id("file-path")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .px(px(11.))
                        .rounded(p.radius(6., 16.))
                        .bg(rgb(p.soft))
                        .child(
                            text(path.clone(), 13., p.ink)
                                .w_full()
                                .truncate()
                                .text_ellipsis_start(),
                        )
                        .tooltip(move |w, cx| Tooltip::new(path.clone()).build(w, cx))
                        .when(!self.creating, |d| {
                            d.cursor_text().on_click(cx.listener(move |_, _, w, cx| {
                                input.update(cx, |i, cx| {
                                    i.focus(w, cx);
                                    i.select_all(w, cx);
                                });
                                cx.notify();
                            }))
                        }),
                )
            });
        row()
            .w_full()
            .h(px(54.))
            .px(px(10.))
            .gap(px(4.))
            .flex_shrink_0()
            .child(tool(
                "file-back",
                "返回",
                Icon::ArrowLeft,
                FileOp::Back,
                self.history.is_empty(),
            ))
            .child(tool(
                "file-up",
                "上一级",
                Icon::ArrowUp,
                FileOp::Up,
                self.folder.parent().is_none(),
            ))
            .child(
                file_control(studio, "file-address", address)
                    .flex_1()
                    .min_w_0(),
            )
            .child(tool(
                "file-go",
                "前往",
                Icon::ArrowRight,
                FileOp::Address,
                false,
            ))
            .child(tool(
                "file-refresh",
                "刷新",
                Icon::RefreshCw,
                FileOp::Refresh,
                self.busy,
            ))
    }

    fn file_row(&self, s: &Studio, index: usize, p: Palette, cx: &Context<Studio>) -> Option<Div> {
        let item = self.items.get(*self.visible.get(index)?)?;
        let selected = self.selected.contains(&item.path);
        let cursor = self.cursor == Some(index);
        let (glyph, tone) = file_icon(item, p);
        let path = item.path.clone();
        let folder = item.folder;
        let tip = if folder {
            path.display().to_string()
        } else {
            format!("{}\n{} 字节", path.display(), item.bytes)
        };
        let id = format!("file-entry-{index}");
        let line = row()
            .id(("file-item", index))
            .w_full()
            .h(px(FILE_ROW_HEIGHT - 2.))
            .relative()
            .role(Role::Button)
            .aria_label(item.name.clone())
            .aria_selected(selected)
            .px(px(10.))
            .gap(px(9.))
            .rounded(p.radius(6., 10.))
            .border_1()
            .border_color(if cursor { tint(p.blue, 135) } else { rgba(0) })
            .when(selected, |d| d.bg(rgb(p.selected)))
            .child(icon(glyph, 17., tone))
            .child(
                text(item.name.clone(), 13.5, p.ink)
                    .flex_1()
                    .truncate()
                    .text_ellipsis_middle()
                    .when(selected, |t| t.font_weight(FontWeight::SEMIBOLD)),
            )
            .when(selected, |d| d.child(icon(Icon::Check, 15., p.blue)))
            .when_else(
                folder,
                |d| d.child(icon(Icon::ChevronRight, 15., p.faint)),
                |d| d.child(tiny(file_size(item.bytes), p).flex_shrink_0()),
            )
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
            .when(!self.creating, |d| {
                d.cursor_pointer()
                    .when(!selected, |d| d.hover(move |h| h.bg(rgb(p.hover))))
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                        // An asynchronous navigation or search can reuse the same row index.
                        let Some(current) = s.files.as_ref().filter(|b| !b.busy && !b.creating)
                        else {
                            return;
                        };
                        if current
                            .visible
                            .get(index)
                            .and_then(|&i| current.items.get(i))
                            .is_none_or(|item| item.path != path)
                        {
                            return;
                        }
                        if let Some(op) = pick(
                            index,
                            folder,
                            current.selected.contains(&path),
                            e.click_count(),
                            e.modifiers(),
                        ) {
                            s.file_action(op, w, cx);
                        }
                    }))
            });
        let line = s.orb_mark(line, coach::Subject::Control(id.clone().into()));
        Some(
            row()
                .w_full()
                .h(px(FILE_ROW_HEIGHT))
                .px(px(8.))
                .child(probe(id, line).w_full()),
        )
    }

    fn entries(&self, s: &Studio, p: Palette, cx: &Context<Studio>) -> Div {
        let list = uniform_list(
            "file-list-rows",
            self.visible.len(),
            cx.processor(move |s, range: Range<usize>, _, cx| {
                range
                    .filter_map(|i| s.files.as_ref()?.file_row(s, i, p, cx))
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let heading = row()
            .w_full()
            .h(px(30.))
            .flex_shrink_0()
            .pl(px(19.))
            .pr(Scrollbar::width() + px(19.))
            .gap(px(8.))
            .child(bold("名称", 12., p.muted))
            .child(tiny(format!("{} 项", count(self.visible.len())), p))
            .child(gap())
            .when(self.mode != Mode::Folder, |d| {
                d.child(bold("大小", 12., p.muted))
            });
        col()
            .flex_1()
            .min_h_0()
            .child(file_control(s, "file-list", heading).w_full())
            .child(hairline(p))
            .child(
                div()
                    .relative()
                    .min_h_0()
                    .flex_1()
                    .child(div().size_full().pr(Scrollbar::width()).child(list))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(Scrollbar::vertical(&self.scroll)),
                    ),
            )
    }

    fn empty(&self, s: &Studio, p: Palette, cx: &Context<Studio>) -> Div {
        let center = col()
            .min_h_0()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(9.))
            .px(px(16.));
        if self.busy {
            center
                .child(ActivityIndicator::new().color(p.blue))
                .child(tiny("正在读取文件夹…", p))
        } else if self.creating {
            center
                .child(icon(Icon::FolderPlus, 34., p.blue))
                .child(text("在下方输入新文件夹的名称", 13., p.muted))
        } else if matches!(self.error, Some(Issue::Location(_))) && !self.loaded {
            center
                .child(icon(Icon::Folder, 32., p.muted))
                .child(file_control(
                    s,
                    "file-retry",
                    action("file-retry", "重新读取", FileOp::Refresh, cx).icon(Icon::RefreshCw),
                ))
        } else if !self.query.read(cx).value().trim().is_empty() {
            center
                .child(icon(Icon::Search, 32., p.muted))
                .child(bold("找不到匹配的项目", 15., p.ink))
                .child(file_control(
                    s,
                    "file-clear",
                    action("file-clear", "清空搜索", FileOp::ClearSearch, cx),
                ))
        } else {
            let label = match self.mode {
                Mode::Folder => "没有子文件夹，可直接选择当前位置",
                Mode::Save => "在下方输入文件名即可保存",
                Mode::Open { .. } => "此处没有可打开的文件",
            };
            center
                .child(icon(Icon::FolderOpen, 34., p.muted))
                .child(text(label, 13., p.muted))
        }
    }

    fn footer(&self, s: &Studio, p: Palette, cx: &Context<Studio>) -> Div {
        let mut footer = row()
            .w_full()
            .h(px(62.))
            .px(px(17.))
            .gap(px(10.))
            .flex_shrink_0();
        if !self.creating {
            footer = footer.child(file_control(
                s,
                "file-new-folder",
                action("file-new-folder", "新建文件夹", FileOp::NewFolder, cx)
                    .icon(Icon::FolderPlus)
                    .style(ButtonStyle::Plain)
                    .disabled(self.busy || !self.loaded),
            ));
        }
        if self.creating || self.mode == Mode::Save {
            let (id, title, input) = if self.creating {
                ("file-new-folder-name", "文件夹名", &self.new_folder)
            } else {
                ("file-name", "文件名", &self.name)
            };
            footer = footer.child(text(title, 13., p.ink).flex_shrink_0()).child(
                file_control(s, id, Input::new(input).h(px(34.)).aria_label(title))
                    .flex_1()
                    .min_w_0(),
            );
        } else {
            let status = match self.mode {
                Mode::Folder => format!(
                    "当前位置  {}",
                    self.folder
                        .file_name()
                        .unwrap_or(self.folder.as_os_str())
                        .to_string_lossy()
                ),
                Mode::Open { .. } if self.selected.len() > 1 => {
                    format!("已选 {} 个文件", count(self.selected.len()))
                }
                Mode::Open { .. } if !self.selected.is_empty() => self.selected[0]
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                Mode::Open { multiple: true } if cfg!(target_os = "macos") => {
                    "按住 ⌘ 或 Shift 可多选".to_string()
                }
                Mode::Open { multiple: true } => "按住 Ctrl 或 Shift 可多选".to_string(),
                _ => String::new(),
            };
            footer = footer.child(tiny(status, p).flex_1());
        }
        let cancel = if self.creating {
            FileOp::CancelCreate
        } else {
            FileOp::Cancel
        };
        let accept = probe(
            "file-accept",
            action("file-accept", self.action_label(), FileOp::Accept, cx)
                .style(ButtonStyle::Filled)
                .disabled(!self.can_accept(cx)),
        );
        footer
            .child(file_control(
                s,
                "file-cancel",
                action("file-cancel", "取消", cancel, cx).style(ButtonStyle::Gray),
            ))
            .child(s.orb_mark(
                accept.relative(),
                coach::Subject::Control("file-accept".into()),
            ))
    }
}

impl Studio {
    pub(crate) fn file_layer(
        &self,
        w: &mut Window,
        p: Palette,
        cx: &mut Context<Studio>,
    ) -> Option<Div> {
        let browser = self.files.as_ref()?;
        let viewport = w.viewport_size();
        let narrow = viewport.width < px(820.) || viewport.height < px(610.);
        let width = (viewport.width - px(40.)).min(px(884.));
        let height = (viewport.height - px(40.)).min(px(590.));
        let radius = p.radius(13., 26.);
        let notice = |message: &str| {
            div()
                .id("file-error")
                .max_h(px(52.))
                .overflow_y_scroll()
                .flex_shrink_0()
                .px(px(16.))
                .py(px(6.))
                .child(probe(
                    "file-error",
                    field_message(p, message.to_owned(), true),
                ))
        };
        let document = col()
            .min_w_0()
            .flex_1()
            .h_full()
            .bg(p.panel())
            .child(browser.address_bar(self, w, p, cx))
            .when_some(browser.error.as_ref(), |d, issue| match issue {
                Issue::Location(err) => d.child(notice(err)),
                Issue::Name(_) => d,
            })
            .child(if browser.busy || browser.visible.is_empty() {
                browser.empty(self, p, cx)
            } else {
                browser.entries(self, p, cx)
            });
        let sheet = col()
            .id("file-browser")
            .role(Role::Dialog)
            .aria_label(browser.title)
            .track_focus(&browser.focus)
            .w(width)
            .h(height)
            .glass_surface(p, Glass::Frosted, radius, rgb(p.sheet))
            .shadow(p.floating_shadow(true))
            .when(!p.glass, |d| d.border_1().border_color(p.stroke()))
            .overflow_hidden()
            .child(browser.heading(self, narrow, p, cx))
            .child(hairline(p))
            .child(
                row()
                    .min_h_0()
                    .flex_1()
                    .w_full()
                    .child(browser.locations(self, narrow, p, cx))
                    .child(div().w(px(1.)).h_full().flex_shrink_0().bg(p.stroke()))
                    .child(document),
            )
            .child(hairline(p))
            .when_some(browser.error.as_ref(), |d, issue| match issue {
                Issue::Name(err) => d.child(notice(err)),
                Issue::Location(_) => d,
            })
            .child(browser.footer(self, p, cx))
            .tab_group()
            .focus_trap("file-browser", &browser.focus);
        Some(
            col()
                .absolute()
                .inset_0()
                .occlude()
                .items_center()
                .justify_center()
                .bg(tint(0x071629, if p.dark { 125 } else { 74 }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(probe("file-browser", sheet)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{FileOp, Modifiers, file_size, pick};

    #[test]
    fn small_files_keep_their_exact_size() {
        assert_eq!(file_size(0), "0 B");
        assert_eq!(file_size(900), "900 B");
        assert_eq!(file_size(1536), "1.5 KiB");
        assert_eq!(file_size(u64::MAX), "16.0 EiB");
    }

    #[test]
    fn navigating_and_multi_selecting_cannot_open_an_unrelated_file() {
        let plain = Modifiers::default();
        assert!(matches!(
            pick(0, true, false, 1, plain),
            Some(FileOp::Pick { open: true, .. })
        ));
        assert!(pick(0, true, false, 2, plain).is_none());
        assert!(matches!(
            pick(0, false, false, 2, plain),
            Some(FileOp::Pick { open: false, .. })
        ));
        assert!(matches!(
            pick(0, false, true, 2, plain),
            Some(FileOp::Pick { open: true, .. })
        ));
        let multi = Modifiers {
            control: true,
            shift: true,
            ..plain
        };
        assert!(matches!(
            pick(3, false, true, 2, multi),
            Some(FileOp::Pick {
                index: 3,
                extend: true,
                range: true,
                open: false
            })
        ));
    }
}
