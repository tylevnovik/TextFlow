//! Exercise the ordinary file browser through measured controls and keyboard
//! events. Fixtures, exports and the project live only in this replay's workspace.
use super::*;
use crate::files::Kind;
use std::{cell::Cell, path::Path, rc::Rc};

mod formats;

const SAMPLE: &str = include_str!("../../../../fixtures/native-smoke.csv");
const ORIGINAL: &[u8] = b"file that must survive a cancelled overwrite";

impl Host {
    pub(super) async fn file_dialogs(&self, cx: &mut AsyncApp) -> Result<()> {
        for (size, prefix) in [((1280., 800.), ""), ((724., 501.), "compact-")] {
            capture::resize(self.h, size, cx).await?;
            let root = self.update(cx, |s, _, _| {
                s.workspace_dir.join(format!("{prefix}documents"))
            })?;
            fs::create_dir(&root)?;
            fs::create_dir(root.join("资料"))?;
            fs::write(root.join("资料").join("研究记录.csv"), SAMPLE)?;
            fs::write(root.join("保留.tfproj"), ORIGINAL)?;
            for i in 1..=3 {
                fs::write(
                    root.join(format!("记录{i}.csv")),
                    format!("id,title,text,year\nR{i},记录{i},第{i}篇城市交通调查记录,2024\n"),
                )?;
            }
            // Make the final row reachable only by scrolling.
            for i in 0..24 {
                fs::write(root.join(format!("附录{i:02}.txt")), "本地文本")?;
            }
            self.key("ctrl-n", cx)?;
            self.ready(cx).await?;
            self.file_input("form-input-name", &format!("文件对话框 {}", size.0), cx)
                .await?;
            self.file_click("form-submit", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.page == Page::Corpus
                    && s.ws.corpus.is_empty()
                    && s.editor.is_none())?,
                "the test project must start with an empty corpus"
            );
            self.update(cx, |s, _, _| s.recent_folder = Some(root.clone()))?;
            self.file_import(&root, prefix, cx).await?;
            self.file_save(&root, prefix, cx).await?;
            self.file_cancel(&root, prefix, cx).await?;
            self.import_policies(&root, prefix, cx).await?;
            self.reader_settings(&root, prefix, cx).await?;
            self.format_comparison(&root, prefix, cx).await?;
        }
        Ok(())
    }

    async fn reader_settings(&self, root: &Path, prefix: &str, cx: &mut AsyncApp) -> Result<()> {
        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        self.file_input("form-input-name", &format!("{prefix}读取设置验证"), cx)
            .await?;
        self.file_click("form-submit", cx).await?;
        let text = root.join("退款.txt");
        let nested = root.join("嵌套.json");
        let book = root.join("门店.xlsx");
        fs::write(
            &text,
            "充电很快，值得推荐。\n续航太差，不推荐。\n\n服务态度好。\n待机很短。\n",
        )?;
        fs::write(
            &nested,
            r#"{"total":2,"data":{"items":[{"id":"0001","text":"到站后步行五分钟。","year":2025},{"id":"0002","text":"最后一班地铁还没到。","year":2026}]}}"#,
        )?;
        fs::write(
            &book,
            include_bytes!("../../../../fixtures/reader-stores.xlsx"),
        )?;
        for (mode, path) in [("txt", text), ("json", nested), ("xlsx", book)] {
            self.update(cx, |s, w, cx| {
                s.preview_sources(
                    vec![path],
                    s.project().unwrap().import_template.clone(),
                    w,
                    cx,
                )
            })??;
            self.frame(&format!("{prefix}reader-{mode}"), cx).await?;
            self.file_click("source-options", cx).await?;
            match mode {
                "txt" => {
                    self.manual_pick(
                        "text_unit",
                        |id, _| id == "line",
                        Some(&format!("{prefix}reader-lines")),
                        cx,
                    )
                    .await?;
                }
                "json" => {
                    self.file_input("form-input-json_path", "data.items", cx)
                        .await?;
                }
                _ => {
                    self.manual_pick("worksheet", |id, _| id == "回访问卷", None, cx)
                        .await?;
                    self.file_input("form-input-header_row", "2", cx).await?;
                }
            }
            self.frame(&format!("{prefix}reader-{mode}-settings"), cx)
                .await?;
            self.submit(cx).await?;
            if mode == "xlsx" {
                self.frame(&format!("{prefix}reader-codes"), cx).await?;
                self.file_click("import-suggest", cx).await?;
                self.file_click("source-options", cx).await?;
                self.file_click("form-switch-raw_numbers", cx).await?;
                self.submit(cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.import.preview["samples"][0]["examples"][0]
                        ["mapped"]["doc_id"]
                        == "1")?,
                    "raw number override did not read stored ID"
                );
                self.file_click("source-options", cx).await?;
                self.file_click("form-switch-raw_numbers", cx).await?;
                self.submit(cx).await?;
            }
            self.frame(&format!("{prefix}reader-{mode}-preview"), cx)
                .await?;
            self.file_click("confirm-import", cx).await?;
            if mode != "txt" {
                ensure!(
                    self.update(cx, |s, _, _| s.confirm.active())?,
                    "missing append confirmation for {mode}"
                );
                capture::checked_click(self.h, "dialog-actions", 1, (30., 20.), cx)?;
                self.file_idle(cx).await?;
            }
            self.frame(&format!("{prefix}reader-{mode}-accepted"), cx)
                .await?;
            self.update(cx, |s, _, _| -> Result<()> {
                let rows = &s.ws.corpus;
                ensure!(!s.import.active, "{mode} import blocked");
                match mode {
                    "txt" => {
                        ensure!(
                            rows.len() == 4
                                && rows.iter().all(|d| d["title"] == "退款"
                                    && !field(d, "raw_text").contains("退款")),
                            "TXT split/file title affected content"
                        )
                    }
                    "json" => ensure!(
                        rows.len() == 6 && rows[4]["doc_id"] == "0001" && rows[5]["year"] == 2026,
                        "JSON wrapper imported instead of rows"
                    ),
                    _ => ensure!(
                        rows.len() == 9
                            && rows[6]["doc_id"] == "00001"
                            && rows[6]["year"] == 2025
                            && rows[8]["institution"] == "北门店",
                        "Excel ID, year or store lost"
                    ),
                }
                Ok(())
            })??;
        }
        Ok(())
    }

    async fn import_policies(&self, root: &Path, prefix: &str, cx: &mut AsyncApp) -> Result<()> {
        use textflow_core::ingest::DedupMode;
        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        self.file_input("form-input-name", &format!("{prefix}独立答卷"), cx)
            .await?;
        self.file_click("form-submit", cx).await?;
        let regular = root.join("已映射.csv");
        let survey = root.join("问卷.csv");
        fs::write(
            &regular,
            "id,title,text\nb1,路线,公交\nb2,线路,地铁\nb3,换乘,小路\nb4,出发,单车\n",
        )?;
        fs::write(
            &survey,
            "编号,评价内容,提交时间,门店\nA1,满意,2023,一店\nA2,满意,2024,二店\nA3,满意,2025,三店\nA4,满意,2025,二店\nA5,不满意,2025,三店\nA6,不满意,2025,三店\n",
        )?;
        self.update(cx, |s, w, cx| {
            s.preview_sources(
                vec![regular, survey],
                s.project().unwrap().import_template.clone(),
                w,
                cx,
            )
        })??;
        self.frame(&format!("{prefix}import-suggestion"), cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.file == 1
                && s.import.blocked_file() == Some(1)
                && s.import.plan(0)["kept"] == 4)?,
            "Unmapped file not flagged"
        );
        self.file_click("confirm-import", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.ws.corpus.is_empty()
                && s.editor
                    .as_ref()
                    .is_some_and(|e| e.form.title.starts_with("选择正文列")))?,
            "Invalid mixed import reached the corpus"
        );
        self.frame(&format!("{prefix}import-choose-body"), cx)
            .await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.file_click("import-suggest", cx).await?;
        self.frame(&format!("{prefix}import-by-text"), cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.plan(0)["kept"] == 4
                && s.import.plan(1)["kept"] == 2
                && s.import.blocked_file().is_none())?,
            "Correcting a file changed the valid mapping"
        );
        // Click the middle segment in the actual GPUI layout.
        self.file_click("import-dedupe", cx).await?;
        self.frame(&format!("{prefix}import-by-id"), cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.mode() == DedupMode::Id
                && s.import.plan(1)["kept"] == 6)?,
            "Survey IDs should keep all six rows"
        );
        let orb = self.visible_target("coach-open", 0, cx)?;
        for id in ["import-dedupe", "confirm-import", "source-options"] {
            ensure!(
                !self.visible_target(id, 0, cx)?.intersects(&orb),
                "Assistant overlaps {id}"
            );
        }
        self.file_click("confirm-import", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.import.active
                && s.ws.corpus.len() == 10
                && s.ws.corpus[5]["doc_id"] == "A2"
                && s.ws.corpus[5]["year"] == 2024
                && s.ws.corpus[5]["institution"] == "二店"
                && s.ws.corpus[5]["raw_text"] == "满意")?,
            "Survey metadata or rows lost"
        );
        self.frame(&format!("{prefix}import-preserved"), cx).await
    }

    // Host::ready waits for the analysis engine. Directory reads have their
    // own ticket and may finish by opening a preview or another modal.
    async fn file_idle(&self, cx: &mut AsyncApp) -> Result<()> {
        for _ in 0..400 {
            self.ready(cx).await?;
            if self.update(cx, |s, _, _| s.files.as_ref().is_none_or(|b| !b.reading()))? {
                return Ok(());
            }
        }
        anyhow::bail!("file browser did not settle")
    }

    async fn file_click(&self, id: &str, cx: &mut AsyncApp) -> Result<()> {
        capture::checked_click(self.h, id, 0, (14., 12.), cx)?;
        self.file_idle(cx).await
    }

    async fn file_input(&self, id: &str, text: &str, cx: &mut AsyncApp) -> Result<()> {
        self.file_click(id, cx).await?;
        self.key(
            if cfg!(target_os = "macos") {
                "cmd-a"
            } else {
                "ctrl-a"
            },
            cx,
        )?;
        self.type_in_browser(id, text, cx).await
    }

    async fn type_in_browser(&self, id: &str, text: &str, cx: &mut AsyncApp) -> Result<()> {
        // Feed the actual focused GPUI text handler. Do not change an editor
        // entity or use the user's system clipboard, even for non-ASCII text.
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| -> Result<()> {
                for ch in text.chars() {
                    let key = Keystroke {
                        key: ch.to_string(),
                        key_char: Some(ch.to_string()),
                        ..Default::default()
                    };
                    ensure!(w.dispatch_keystroke(key, cx), "{id} did not receive {ch:?}");
                    w.draw(cx).clear(cx);
                }
                Ok(())
            })
        })??;
        self.file_idle(cx).await
    }

    fn file_at(&self, expected: &Path, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |s, _, _| -> Result<()> {
            let b = s
                .files
                .as_ref()
                .context("file browser unexpectedly closed")?;
            ensure!(
                b.at(expected) && !b.reading() && b.problem().is_none(),
                "expected folder {}, problem {:?}",
                expected.display(),
                b.problem()
            );
            ensure!(
                !s.accepts_files(),
                "the page behind the sheet still accepts file drops"
            );
            Ok(())
        })?
    }

    async fn file_shot(&self, prefix: &str, label: &str, cx: &mut AsyncApp) -> Result<()> {
        let sheet = self.visible_target("file-browser", 0, cx)?;
        self.update(cx, |_, w, cx| -> Result<()> {
            for id in [
                "file-address",
                "file-search",
                "file-cancel",
                "file-accept",
                "file-back",
                "file-up",
            ] {
                let hit = capture::check_target(id, 0, (18., 16.), w, cx)?;
                ensure!(sheet.contains(&hit.center()), "{id} is outside its dialog");
            }
            Ok(())
        })??;
        self.frame(&format!("{prefix}files-{label}"), cx).await
    }

    async fn file_entry(
        &self,
        path: &Path,
        modifiers: Modifiers,
        click_count: usize,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let index = self
            .update(cx, |s, _, _| s.files.as_ref()?.file_index(path))?
            .with_context(|| format!("missing file {}", path.display()))?;
        let id = format!("file-entry-{index}");
        let position = self.visible_target(&id, 0, cx)?.center();
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| {
                capture::Pointer::Move.dispatch(position, w, cx);
                w.draw(cx).clear(cx);
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position,
                        modifiers,
                        click_count,
                        button: MouseButton::Left,
                        ..Default::default()
                    }),
                    cx,
                );
                w.draw(cx).clear(cx);
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        modifiers,
                        click_count,
                        button: MouseButton::Left,
                    }),
                    cx,
                );
                w.draw(cx).clear(cx);
            })
        })?;
        self.file_idle(cx).await
    }

    /// Explain the same controls used below, including an enabled write action.
    /// Neither taking the tour nor asking about a row may invoke its callback.
    async fn file_help(
        &self,
        root: &Path,
        prefix: &str,
        scene: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        use crate::coach::Subject;
        self.key("f2", cx)?;
        self.file_idle(cx).await?;
        self.coach_card_button("orb-tour", cx)?;
        let mut seen = Vec::new();
        for index in 1..=8 {
            let (_, _, total, subject, explanation) = self.intro_at(scene, index, cx).await?;
            let Subject::Control(id) = subject else {
                anyhow::bail!("underlying target {subject:?}")
            };
            ensure!(id.starts_with("file-"), "unrelated control {id}");
            let target = self.visible_target("orb-highlight", 0, cx)?;
            let control = self.visible_target(&id, 0, cx)?;
            self.frame(&format!("{prefix}{scene}-tour-{index}"), cx)
                .await?;
            ensure!(
                control.contains(&target.center()),
                "detached file target {id}: {target:?} vs {control:?}"
            );
            if id == "file-accept" {
                let summary = match scene {
                    "files" => "预览",
                    "files-save" => "替换",
                    "files-create" => "创建",
                    "files-folder" => "目录",
                    _ => unreachable!(),
                };
                ensure!(
                    explanation.contains(summary),
                    "wrong operation {explanation}"
                );
            }
            seen.push(id.to_string());
            self.coach_card_button("tour-next", cx)?;
            if index == total {
                break;
            }
        }
        self.file_idle(cx).await?;
        let mut expected = if scene == "files-create" {
            vec!["file-new-folder-name"]
        } else {
            vec!["file-locations", "file-address", "file-search", "file-list"]
        };
        if scene == "files-save" {
            expected.push("file-name");
        }
        expected.push("file-accept");
        ensure!(seen == expected, "{scene}: {seen:?}");
        for id in ["file-accept", "file-entry-1"] {
            if id == "file-entry-1" && scene != "files" {
                continue;
            }
            self.coach_card_button("orb-pick", cx)?;
            self.file_idle(cx).await?;
            self.file_click(id, cx).await?;
            self.file_at(root, cx)?;
            let readout = self.update(cx, |s, _, _| s.orb_readout())?;
            ensure!(
                matches!(&readout, Some((Some(Subject::Control(key)),body)) if key == id && !body.contains("暂时没有单独说明")),
                "file inspection {scene}/{id} returned {readout:?}"
            );
            self.frame(&format!("{prefix}{scene}-explain-{id}"), cx)
                .await?;
        }
        self.coach_card_button("coach-hide", cx)?;
        self.file_idle(cx).await?;
        self.file_at(root, cx)
    }

    async fn file_import(&self, root: &Path, prefix: &str, cx: &mut AsyncApp) -> Result<()> {
        self.key("ctrl-i", cx)?;
        self.file_idle(cx).await?;
        self.file_at(root, cx)?;
        ensure!(
            self.update(cx, |s, _, _| s
                .files
                .as_ref()
                .unwrap()
                .file_index(&root.join("保留.tfproj"))
                .is_none())?,
            "the corpus chooser exposes project backups"
        );
        self.file_shot(prefix, "open", cx).await?;
        self.key("end", cx)?;
        self.file_idle(cx).await?;
        let last = root.join("附录23.txt");
        ensure!(
            self.update(cx, |s, _, _| s
                .files
                .as_ref()
                .is_some_and(|b| b.picked(&last)))?,
            "End did not select the final file"
        );
        self.file_shot(prefix, "scroll", cx).await?;
        // A virtual row can be measured but clipped under the footer.
        // A real click at its center must reach the row and toggle it off.
        let toggle = Modifiers {
            control: true,
            ..Default::default()
        };
        self.file_entry(&last, toggle, 1, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .files
                .as_ref()
                .is_some_and(|b| !b.picked(&last)))?,
            "the last file is not clickable after End"
        );
        self.file_input("file-address", "不存在的目录", cx).await?;
        self.key("enter", cx)?;
        self.file_idle(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .files
                .as_ref()
                .is_some_and(|b| b.at(root) && b.problem().is_some()))?,
            "failed navigation must leave the previous folder accessible"
        );
        self.visible_target("file-error", 0, cx)?;
        self.file_shot(prefix, "error", cx).await?;
        self.file_click("file-refresh", cx).await?;
        self.file_at(root, cx)?;
        let subdir = root.join("资料");
        self.key("ctrl-l", cx)?;
        self.file_idle(cx).await?;
        self.type_in_browser("file-address", "资料", cx).await?;
        self.file_click("file-go", cx).await?;
        self.file_at(&subdir, cx)?;
        self.file_click("file-up", cx).await?;
        self.file_at(root, cx)?;
        self.file_click("file-back", cx).await?;
        self.file_at(&subdir, cx)?;
        self.key("alt-up", cx)?;
        self.file_idle(cx).await?;
        self.file_at(root, cx)?;

        let record = root.join("记录2.csv");
        let mut address = record.clone();
        if cfg!(windows) {
            address.set_extension("CSV");
        }
        self.file_input("file-address", &format!(r#""{}""#, address.display()), cx)
            .await?;
        self.key("enter", cx)?;
        self.file_idle(cx).await?;
        self.file_at(root, cx)?;
        ensure!(
            self.update(cx, |s, _, _| s
                .files
                .as_ref()
                .is_some_and(|b| b.picked(&record)))?,
            "a quoted full path should select the file without importing it"
        );

        self.key("ctrl-f", cx)?;
        self.file_idle(cx).await?;
        self.type_in_browser("file-search", "没有匹配项", cx)
            .await?;
        self.file_shot(prefix, "empty", cx).await?;
        self.file_click("file-clear", cx).await?;
        self.type_in_browser("file-search", "记录", cx).await?;
        let [first, second, third] = [1, 2, 3].map(|i| root.join(format!("记录{i}.csv")));
        ensure!(
            self.update(cx, |s, _, _| s.files.as_ref().is_some_and(|b| b
                .file_index(&first)
                == Some(0)
                && b.file_index(&third) == Some(2)
                && b.file_index(&last).is_none()))?,
            "search did not filter the actual file rows"
        );
        let plain = Modifiers::default();
        self.file_entry(&first, plain, 1, cx).await?;
        self.file_entry(
            &third,
            Modifiers {
                shift: true,
                ..plain
            },
            1,
            cx,
        )
        .await?;
        self.file_entry(&second, toggle, 1, cx).await?;
        self.file_shot(prefix, "multiple", cx).await?;
        self.file_help(root, prefix, "files", cx).await?;
        self.file_click("file-accept", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.files.is_none()
                && s.import.active
                && !s.import.stale
                && s.import.paths == [first, third]
                && rows(&s.import.preview["samples"]).len() == 2
                && s.ws.corpus.is_empty())?,
            "Shift range / Ctrl toggle did not produce the two-file preview"
        );
        self.frame(&format!("{prefix}files-preview"), cx).await?;
        self.file_click("back-corpus", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.import.active
                && s.import.paths.is_empty()
                && s.ws.corpus.is_empty()
                && s.project().is_some_and(|p| p.source_files.is_empty()))?,
            "cancelling preview changed the project or retained source paths"
        );

        self.key("ctrl-i", cx)?;
        self.file_idle(cx).await?;
        self.file_entry(&subdir, plain, 1, cx).await?;
        self.file_at(&subdir, cx)?;
        let csv = subdir.join("研究记录.csv");
        self.file_entry(&csv, plain, 1, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .files
                .as_ref()
                .is_some_and(|b| b.picked(&csv)))?,
            "single click should select without opening"
        );
        self.file_entry(&csv, plain, 2, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.files.is_none()
                && s.import.active
                && s.import.paths == [csv]
                && s.import.preview["samples"][0]["count"] == 18)?,
            "double click did not open the selected file"
        );
        self.file_click("confirm-import", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.import.active && s.ws.corpus.len() == 18)?,
            "the confirmed CSV did not import all documents"
        );
        self.frame(&format!("{prefix}files-imported"), cx).await
    }

    async fn file_save(&self, root: &Path, prefix: &str, cx: &mut AsyncApp) -> Result<()> {
        let open = |cx: &mut AsyncApp| {
            self.update(cx, |s, w, cx| {
                s.save_as(
                    "项目副本.tfproj",
                    Op::ExportProjectBackup,
                    json!({"project_id":s.pid()}),
                    w,
                    cx,
                );
            })
        };
        open(cx)?;
        self.file_idle(cx).await?;
        self.file_at(&root.join("资料"), cx)?;
        let samples = crate::files::examples().context("no sample directory")?;
        ensure!(
            self.update(cx, |s, _, _| s
                .files
                .as_ref()
                .is_some_and(|b| b.place_index(&samples).is_none()))?,
            "a backup should not suggest the bundled corpus directory"
        );
        self.file_help(&root.join("资料"), prefix, "files-save", cx)
            .await?;
        ensure!(!root.join("资料").join("项目副本.tfproj").exists());
        self.file_click("file-up", cx).await?;
        self.file_at(root, cx)?;
        self.file_click("file-new-folder", cx).await?;
        self.file_input("file-new-folder-name", "NUL", cx).await?;
        self.frame(&format!("{prefix}files-reserved-input"), cx)
            .await?;
        let orb = self.visible_target("coach-open", 0, cx)?;
        for id in ["file-accept", "file-cancel", "file-new-folder-name"] {
            ensure!(
                !self.visible_target(id, 0, cx)?.intersects(&orb),
                "Assistant overlaps {id} while creating a folder"
            );
        }
        self.file_click("file-accept", cx).await?;
        self.frame(&format!("{prefix}files-reserved-error"), cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .files
                .as_ref()
                .is_some_and(|b| b.problem().is_some()))?,
            "reserved folder name should show an actionable error"
        );
        self.visible_target("file-error", 0, cx)?;
        self.file_click("file-cancel", cx).await?;
        self.file_at(root, cx)?;
        self.file_click("file-new-folder", cx).await?;
        self.file_input("file-new-folder-name", "备份", cx).await?;
        self.file_shot(prefix, "new-folder", cx).await?;
        self.file_help(root, prefix, "files-create", cx).await?;
        ensure!(!root.join("备份").exists());
        self.key("enter", cx)?;
        self.file_idle(cx).await?;
        let backup = root.join("备份");
        self.file_at(&backup, cx)?;
        ensure!(backup.is_dir());
        self.file_input("file-name", "我的项目.csv", cx).await?;
        self.file_click("file-accept", cx).await?;
        self.visible_target("file-error", 0, cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.files.as_ref().is_some_and(|b| {
                b.at(&backup) && !b.reading() && b.problem().is_some_and(|t| t.contains(".tfproj"))
            }) && !s.accepts_files())?,
            "a wrong extension should keep the dialog in place and explain the required format"
        );
        ensure!(!backup.join("我的项目.csv").exists());
        self.file_shot(prefix, "save-error", cx).await?;
        self.file_input("file-name", "我的项目", cx).await?;
        self.file_at(&backup, cx)?;
        self.file_shot(prefix, "save", cx).await?;
        self.file_click("file-accept", cx).await?;
        ensure!(
            fs::read(backup.join("我的项目.tfproj"))?.starts_with(b"PK")
                && self.update(cx, |s, _, _| s
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.form.title == "导出完成"))?,
            "save did not preserve the requested name and default extension"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;

        let original = root.join("保留.tfproj");
        for replace in [false, true] {
            open(cx)?;
            self.file_idle(cx).await?;
            if !replace {
                self.file_click("file-up", cx).await?;
            }
            self.file_at(root, cx)?;
            self.file_entry(&original, Modifiers::default(), 1, cx)
                .await?;
            self.file_click("file-accept", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.files.is_none() && s.confirm.active())?
                    && fs::read(&original)? == ORIGINAL,
                "an existing file was written before confirmation"
            );
            if !replace {
                self.frame(&format!("{prefix}files-overwrite"), cx).await?;
            }
            capture::checked_click(
                self.h,
                "dialog-actions",
                usize::from(replace),
                (18., 12.),
                cx,
            )?;
            self.ready(cx).await?;
            ensure!(!self.update(cx, |s, _, _| s.confirm.active())?);
            if replace {
                ensure!(
                    fs::read(&original)?.starts_with(b"PK"),
                    "confirmed overwrite did not produce a project package"
                );
                self.key("escape", cx)?;
            } else {
                ensure!(
                    fs::read(&original)? == ORIGINAL,
                    "declined overwrite altered the original"
                );
            }
            self.ready(cx).await?;
        }
        Ok(())
    }

    async fn file_cancel(&self, root: &Path, prefix: &str, cx: &mut AsyncApp) -> Result<()> {
        // Issue the confirmation and Escape in one window update. There is
        // no opportunity for a background result to win by timing alone.
        let called = Rc::new(Cell::new(false));
        let callback = called.clone();
        self.update(cx, |s, w, cx| {
            s.choose_files(Kind::Corpus, move |_, _, _, _| callback.set(true), w, cx)
        })?;
        self.file_idle(cx).await?;
        self.file_at(root, cx)?;
        self.file_entry(&root.join("记录1.csv"), Modifiers::default(), 1, cx)
            .await?;
        self.visible_target("file-accept", 0, cx)?;
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| -> Result<()> {
                capture::click("file-accept", 0, w, cx)?;
                ensure!(
                    self.view
                        .read(cx)
                        .files
                        .as_ref()
                        .is_some_and(|b| b.reading()),
                    "the actual acceptance request was not pending"
                );
                capture::key("escape", w, cx)
            })
        })??;
        ensure!(
            self.update(cx, |s, _, _| s.files.is_none())?,
            "Escape did not close the pending sheet"
        );
        ensure!(!called.get(), "a cancelled file reached the callback");
        let before = self.update(cx, |s, w, cx| {
            s.pick_model_root(w, cx);
            s.model_root()
        })?;
        self.file_idle(cx).await?;
        self.file_at(root, cx)?;
        ensure!(
            self.update(cx, |s, _, _| s
                .files
                .as_ref()
                .unwrap()
                .file_index(&root.join("记录1.csv"))
                .is_none())?,
            "folder mode still lists regular files"
        );
        self.file_help(root, prefix, "files-folder", cx).await?;
        self.file_entry(&root.join("备份"), Modifiers::default(), 1, cx)
            .await?;
        self.file_at(&root.join("备份"), cx)?;
        self.file_shot(prefix, "folder", cx).await?;
        self.file_click("file-cancel", cx).await?;
        ensure!(
            !called.get()
                && self.update(cx, |s, _, _| s.files.is_none()
                    && s.editor.is_none()
                    && s.model_root() == before
                    && s.recent_folder.as_deref() == Some(root))?,
            "cancelled navigation changed the model root or delivered an obsolete callback"
        );
        self.frame(&format!("{prefix}files-cancelled"), cx).await
    }
}
