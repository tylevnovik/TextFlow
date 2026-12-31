//! Captures and input dispatch are compiled only with the capture feature.
use super::*;
use anyhow::{Context as _, Result, ensure};
use gpui_liquid_glass::capture;
mod assistant_layers;
mod coach;
mod coach_manual;
mod coach_paths;
mod coach_search;
mod coach_tools;
mod exercise;
mod extensions;
mod feedback;
mod figures;
mod files;
mod film;
mod introduction;
mod modals;
mod models;
mod node_edit;
mod node_library;
mod opening;
mod orb;
mod page_tours;
mod pickers;
mod ports;
mod scale_graph;
mod semantic;
mod topics;
mod tutorial;
use std::{fs, time::Duration};

pub fn requested() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--verify")) {
        return false;
    }
    let output = PathBuf::from(args.next().expect("supply a new output directory"));
    fs::create_dir(&output).expect("use a fresh directory");
    let source = args.next();
    let exercise = source.as_deref() == Some(std::ffi::OsStr::new("--exercise"));
    let branch = source.as_deref() == Some(std::ffi::OsStr::new("--branches"));
    let extensions = source.as_deref() == Some(std::ffi::OsStr::new("--extensions"));
    let files = source.as_deref() == Some(std::ffi::OsStr::new("--files"));
    let models = source.as_deref() == Some(std::ffi::OsStr::new("--models"));
    let semantic = source.as_deref() == Some(std::ffi::OsStr::new("--semantic"));
    let pickers = source.as_deref() == Some(std::ffi::OsStr::new("--pickers"));
    let modals = source.as_deref() == Some(std::ffi::OsStr::new("--modals"));
    let nodes = source.as_deref() == Some(std::ffi::OsStr::new("--nodes"));
    let graph_scale = source.as_deref() == Some(std::ffi::OsStr::new("--graph-scale"));
    let figures = source.as_deref() == Some(std::ffi::OsStr::new("--figures"));
    let ports = source.as_deref() == Some(std::ffi::OsStr::new("--ports"));
    let feedback = source.as_deref() == Some(std::ffi::OsStr::new("--feedback"));
    let topics = source.as_deref() == Some(std::ffi::OsStr::new("--topics"));
    let node_library = source.as_deref() == Some(std::ffi::OsStr::new("--node-library"));
    let tutorial = source.as_deref() == Some(std::ffi::OsStr::new("--tutorial"));
    let coach = source.as_deref() == Some(std::ffi::OsStr::new("--coach"));
    let coach_tools = source.as_deref() == Some(std::ffi::OsStr::new("--coach-tools"));
    let coach_paths = source.as_deref() == Some(std::ffi::OsStr::new("--coach-paths"));
    let coach_labs = source.as_deref() == Some(std::ffi::OsStr::new("--coach-labs"));
    let coach_search = source.as_deref() == Some(std::ffi::OsStr::new("--coach-search"));
    let coach_manual_extra =
        source.as_deref() == Some(std::ffi::OsStr::new("--coach-manual-extra"));
    let coach_manual = source.as_deref() == Some(std::ffi::OsStr::new("--coach-manual"));
    let coach_index = source.as_deref() == Some(std::ffi::OsStr::new("--coach-index"));
    let orb = source.as_deref() == Some(std::ffi::OsStr::new("--orb"));
    let opening = source.as_deref() == Some(std::ffi::OsStr::new("--opening"));
    let first_course = source.as_deref() == Some(std::ffi::OsStr::new("--first-course"));
    let introduction = source.as_deref() == Some(std::ffi::OsStr::new("--introduction"));
    let page_tours = source.as_deref() == Some(std::ffi::OsStr::new("--page-tours"));
    let layers = source.as_deref() == Some(std::ffi::OsStr::new("--assistant-layers"));
    let interactive = orb
        || opening
        || introduction
        || first_course
        || page_tours
        || layers
        || coach
        || coach_tools
        || coach_paths
        || coach_labs
        || coach_search
        || coach_manual
        || coach_manual_extra
        || coach_index
        || tutorial
        || exercise
        || branch
        || extensions
        || files
        || models
        || semantic
        || pickers
        || modals
        || node_library
        || ports
        || figures
        || graph_scale
        || feedback
        || topics
        || nodes;
    let workspace = engine::default_workspace().expect("test workspace");
    assert!(
        std::env::var_os("TEXTFLOW_WORKSPACE_ROOT").is_some()
            && workspace.starts_with(std::env::temp_dir()),
        "a private workspace under TEMP is required"
    );
    if interactive {
        assert!(
            !workspace.exists(),
            "exercise requires a fresh temporary workspace"
        );
    }
    let loaded = source.filter(|_| !interactive).map(|path| {
        serde_json::from_slice::<Workspace>(&fs::read(path).expect("load snapshot"))
            .expect("workspace schema")
    });
    let movie = opening.then(film::Movie::requested).flatten();
    capture::run(
        Settings {
            mode: Mode::Light,
            motion: if movie.is_some() {
                Motion::Full
            } else {
                Motion::Reduced
            },
            ..Default::default()
        },
        move |w, cx| Studio::new(loaded, w, cx),
        async move |h, view, cx| {
            let host = Host {
                h,
                view,
                output,
                movie,
            };
            host.ready(cx).await?;
            if opening {
                host.opening(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI first launch tour complete",
                )?;
                return Ok(());
            }
            if host.update(cx, |s, _, _| s.opening_snapshot().is_some())? {
                host.skip_to_choices(cx).await?;
            }
            if first_course {
                host.first_course(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "First course and all automatic introductions complete",
                )?;
                return Ok(());
            }
            if introduction {
                host.introduction(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI introductions complete",
                )?;
                return Ok(());
            }
            // The per-page introduction is still independently available.
            if host.update(cx, |s, _, _| {
                s.coach.welcome && !s.orb_touring() && !s.prefs.manual_introductions
            })? {
                host.coach_card_button("orb-tour", cx)?;
                host.ready(cx).await?;
                host.ready(cx).await?;
                ensure!(
                    host.update(cx, |s, _, _| s.orb_touring())?,
                    "a user-requested first project tour did not start"
                );
            }
            if host.update(cx, |s, _, _| s.orb_touring())? {
                host.frame("first-introduction", cx).await?;
                capture::checked_click(host.h, "tour-stop", 0, (24., 9.), cx)?;
                host.ready(cx).await?;
            }
            if feedback {
                host.feedback(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI feedback workflow complete",
                )?;
                return Ok(());
            }
            if graph_scale {
                host.graph_scale(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI graph input frames complete",
                )?;
                return Ok(());
            }
            if figures {
                host.paper_figures(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI mapped figures and evidence complete",
                )?;
                return Ok(());
            }
            if ports {
                host.port_connections(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI port connections complete",
                )?;
                return Ok(());
            }
            // An explicitly opened tour returns to the user's exercise choices.
            if host.update(cx, |s, _, _| s.coach.welcome)? {
                host.assistant_clear(true, &[], cx)?;
                host.visible_target("coach-manual", 0, cx)?;
            }
            if topics {
                host.topic_history(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI topic history complete",
                )?;
                return Ok(());
            }
            if node_library {
                host.node_library(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI node library and default inference complete",
                )?;
                return Ok(());
            }
            if layers {
                host.assistant_layers(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI assistant layers complete",
                )?;
                return Ok(());
            }
            if page_tours {
                host.page_tours(cx).await?;
                fs::write(host.output.join("verified.txt"), "GPUI page tours complete")?;
                return Ok(());
            }
            if orb {
                host.orb(cx).await?;
                fs::write(host.output.join("verified.txt"), "GPUI orb replay complete")?;
                return Ok(());
            }
            if coach_manual_extra {
                host.coach_manual_extra(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI coach extra manual replay complete",
                )?;
                return Ok(());
            }
            if coach_manual {
                host.coach_manual(true, cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI coach manual replay complete",
                )?;
                return Ok(());
            }
            if coach_index {
                host.audit_coach_catalog(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI coach index replay complete",
                )?;
                return Ok(());
            }
            if coach_search {
                host.coach_search(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI coach search replay complete",
                )?;
                return Ok(());
            }
            if coach_labs {
                host.coach_labs(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI coach labs replay complete",
                )?;
                return Ok(());
            }
            if coach_paths {
                host.coach_paths(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI coach paths replay complete",
                )?;
                return Ok(());
            }
            if coach_tools {
                host.coach_tools(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI coach tools replay complete",
                )?;
                return Ok(());
            }
            if coach {
                host.coach(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI coach replay complete",
                )?;
                return Ok(());
            }
            if interactive || host.update(cx, |s, _, _| s.coach.welcome)? {
                // The existing replays begin in the first teaching project.
                // Use the reference action in the floating course card.
                host.open_reference(cx).await?;
            }
            if files {
                host.file_dialogs(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI file browser replay complete",
                )?;
                return Ok(());
            }
            if modals || exercise {
                host.modals(modals, cx).await?;
                if modals {
                    fs::write(
                        host.output.join("verified.txt"),
                        "GPUI modal replay complete",
                    )?;
                    return Ok(());
                }
            }
            if pickers {
                host.pickers(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI picker replay complete",
                )?;
                return Ok(());
            }
            if models || semantic {
                host.models(cx).await?;
                if semantic {
                    host.semantic(cx).await?;
                    fs::write(
                        host.output.join("verified.txt"),
                        "GPUI semantic replay complete",
                    )?;
                } else {
                    fs::write(
                        host.output.join("verified.txt"),
                        "GPUI models replay complete",
                    )?;
                }
                return Ok(());
            }
            if extensions {
                host.extensions(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI extensions replay complete",
                )?;
                return Ok(());
            }
            if tutorial {
                host.tutorial(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI tutorial replay complete",
                )?;
                return Ok(());
            }
            if branch || nodes {
                let next = host
                    .update(cx, |s, _, _| {
                        s.ws.recent_projects
                            .iter()
                            .max_by_key(|p| p.document_count)
                            .map(|p| p.id.clone())
                    })?
                    .context("missing teaching project")?;
                host.update(cx, |s, w, cx| {
                    s.send(Op::OpenProject, json!({"project_id":next}), w, cx)
                })?;
                host.ready(cx).await?;
                capture::resize(host.h, (1280., 800.), cx).await?;
                if nodes {
                    host.update(cx, |s, w, cx| s.go(Page::Workflow, w, cx))?;
                    host.frame("nodes-start", cx).await?;
                    host.graph_gestures(cx).await?;
                    host.node_editors(cx).await?;
                    fs::write(
                        host.output.join("verified.txt"),
                        "GPUI graph editor replay complete",
                    )?;
                    return Ok(());
                }
                host.parallel_nodes(cx).await?;
                fs::write(
                    host.output.join("verified.txt"),
                    "GPUI branch replay complete",
                )?;
                return Ok(());
            }
            if exercise {
                host.populate(cx).await?
            }
            host.verify(cx).await?;
            if exercise {
                host.roundtrip(cx).await?;
                host.large_table(cx).await?;
                host.find_objects(cx).await?;
                host.extensions(cx).await?;
                host.models(cx).await?;
                host.semantic(cx).await?
            }
            fs::write(host.output.join("verified.txt"), "GPUI replay complete")?;
            Ok(())
        },
    );
    true
}

struct Host {
    h: AnyWindowHandle,
    view: Entity<Studio>,
    output: PathBuf,
    movie: Option<film::Movie>,
}
impl Host {
    async fn ready(&self, cx: &mut AsyncApp) -> Result<()> {
        for _ in 0..6000 {
            cx.background_executor()
                .timer(Duration::from_millis(36))
                .await;
            let done = cx.update(|cx| {
                self.h.update(cx, |_, w, cx| {
                    w.refresh();
                    w.draw(cx).clear(cx);
                    let s = self.view.read(cx);
                    if let Some(err) = s.error.clone() {
                        anyhow::bail!("{err}")
                    }
                    Ok(s.busy.is_none()
                        && s.graph.checking.is_none()
                        && s.analysis.loading.is_none()
                        && s.grid.job.is_none()
                        && s.files.as_ref().is_none_or(|b| !b.reading()))
                })
            })??;
            if done {
                return Ok(());
            }
        }
        anyhow::bail!("workspace loading timed out")
    }
    async fn frame(&self, label: &str, cx: &mut AsyncApp) -> Result<()> {
        self.ready(cx).await?;
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| {
                capture::Pointer::Move.dispatch(point(px(1.), px(1.)), w, cx);
                w.draw(cx).clear(cx);
            })
        })?;
        capture::save_frame(self.h, self.output.join(format!("{label}.png")), cx)
    }
    fn click(&self, label: &str, i: usize, cx: &mut AsyncApp) -> Result<()> {
        cx.update(|cx| {
            self.h
                .update(cx, |_, w, cx| capture::click(label, i, w, cx))
        })?
    }
    fn key(&self, k: &'static str, cx: &mut AsyncApp) -> Result<()> {
        cx.update(|cx| self.h.update(cx, |_, w, cx| capture::key(k, w, cx)))?
    }
    fn update<T>(
        &self,
        cx: &mut AsyncApp,
        f: impl FnOnce(&mut Studio, &mut Window, &mut Context<Studio>) -> T,
    ) -> Result<T> {
        cx.update(|cx| {
            self.h
                .update(cx, |_, w, cx| self.view.update(cx, |s, cx| f(s, w, cx)))
        })
    }
    async fn verify(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.frame("overview", cx).await?;
        self.click("destinations", 0, cx)?;
        self.frame("projects", cx).await?;
        self.click("destinations", 2, cx)?;
        // The preceding run is already captured with its acknowledgment.
        self.update(cx, |s, _, _| s.notice.clear())?;
        self.frame("home", cx).await?;
        self.click("guide-open", 0, cx)?;
        self.frame("guide", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.guide.as_ref().and_then(guide::Guide::title)
                == Some("第一次做分析")
                && !s.accepts_files())?,
            "guide entry failed"
        );
        // The overview is a short introduction. Exercise paging on the
        // full walkthrough, then switch chapters while scrolled down.
        self.key("down", cx)?;
        self.frame("guide-files", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.guide.as_ref().is_some_and(|g| {
                g.title() == Some("在应用里选文件") && g.reader.offset().y == px(0.)
            }))?,
            "guide did not open the file browser chapter at the top"
        );
        self.key("down", cx)?;
        self.frame("guide-personal", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.guide.as_ref().is_some_and(|g| {
                g.title() == Some("用自己的资料做分析")
                    && g.reader.offset().y == px(0.)
                    && g.reader.max_offset().y > px(0.)
            }))?,
            "guide did not open a scrollable personal walkthrough at the top"
        );
        for (key, at_top) in [("pagedown", false), ("pageup", true), ("pagedown", false)] {
            self.key(key, cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.guide.as_ref().is_some_and(|g| {
                    let y = g.reader.offset().y;
                    g.title() == Some("用自己的资料做分析")
                        && if at_top { y == px(0.) } else { y < px(0.) }
                }))?,
                "guide {key} failed on the personal walkthrough"
            );
        }
        self.frame("guide-page-down", cx).await?;
        self.key("down", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.guide.as_ref().is_some_and(|g| {
                g.title() == Some("项目、模板与备份") && g.reader.offset().y == px(0.)
            }))?,
            "guide keyboard selection did not open the next chapter at the top"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.click("destinations", 3, cx)?;
        self.frame("corpus", cx).await?;
        cx.update(|cx| self.h.update(cx, |_, w, cx| capture::key("enter", w, cx)))??;
        self.frame("editor", cx).await?;
        let previous = self.update(cx, |_, w, cx| w.focused(cx))?;
        self.key("f1", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_some()
                && s.guide.as_ref().and_then(guide::Guide::title)
                    == Some("导入语料与构造正文"))?,
            "guide focus over modal editor"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, w, cx| s.guide.is_none()
                && s.editor.is_some()
                && w.focused(cx) == previous)?,
            "guide displaced editor"
        );
        cx.update(|cx| self.h.update(cx, |_, w, cx| capture::key("escape", w, cx)))??;
        capture::resize(self.h, (760., 548.), cx).await?;
        self.frame("compact", cx).await?;
        cx.update(|cx| {
            self.h
                .update(cx, |_, w, cx| appearance::set_mode(Mode::Dark, w, cx))
        })?;
        self.frame("dark", cx).await?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.key("f1", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| {
            s.guide
                .as_ref()
                .context("guide is closed")?
                .input
                .update(cx, |t, cx| t.set_value("乱码 GB18030", w, cx));
            Ok::<_, anyhow::Error>(())
        })??;
        self.frame("guide-query", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.guide.as_ref().and_then(guide::Guide::title)
                == Some("遇到乱码、说明行或多张表"))?,
            "guide query failed"
        );
        self.update(cx, |s, w, cx| {
            s.guide
                .as_ref()
                .context("guide is closed")?
                .input
                .update(cx, |t, cx| t.set_value("C-Value F1@10", w, cx));
            Ok::<_, anyhow::Error>(())
        })??;
        self.frame("compact-keyword-benchmark", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.guide.as_ref().and_then(guide::Guide::title)
                == Some("无模型方法的效果"))?,
            "the offline guide lost the keyword benchmark"
        );
        self.key("f1", cx)?;
        self.ready(cx).await?;
        capture::resize(self.h, (760., 548.), cx).await?;
        self.click("destinations", 4, cx)?;
        self.frame("compact-dag", cx).await?;
        cx.update(|cx| {
            self.h
                .update(cx, |_, w, cx| appearance::set_mode(Mode::Light, w, cx))
        })?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.frame("workflow", cx).await?;
        if self.update(cx, |s, _, _| s.graph.draft.native_profile())? {
            self.key("ctrl-k", cx)?;
            self.frame("check", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.form.title == "原生工作流检查通过"))?,
                "workflow preflight failed"
            );
            self.key("escape", cx)?;
        }
        self.graph_gestures(cx).await?;
        self.key("-", cx)?;
        self.key("right", cx)?;
        self.frame("pan", cx).await?;
        self.key("enter", cx)?;
        self.frame("params", cx).await?;
        self.key("escape", cx)?;
        self.key("home", cx)?;
        self.frame("fit", cx).await?;
        self.key("=", cx)?;
        self.frame("detail-zoom", cx).await?;
        self.key("home", cx)?;
        self.ready(cx).await?;
        self.click("destinations", 4, cx)?;
        self.frame("dictionary", cx).await?;
        self.update(cx, |s, w, cx| s.go(Page::Settings, w, cx))?;
        self.frame("settings", cx).await?;
        if self.update(cx, |s, _, _| s.ws.workflow().is_some())? {
            for (index, incremental) in [(1, true), (0, false)] {
                self.click("run-mode", index, cx)?;
                self.ready(cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.graph.incremental)? == incremental,
                    "workflow run policy did not change"
                );
            }
        }
        for (index, n) in [(2, 2), (0, 0)] {
            self.click("thread-limit", index, cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.prefs.threads)? == n,
                "thread selector failed: {n}"
            );
        }
        self.click("destinations", 7, cx)?;
        self.frame("results", cx).await?;
        if self.update(cx, |s, _, _| {
            s.project().is_some_and(|p| {
                p.name == "城市与知识流动"
                    && p.latest()
                        .is_some_and(|run| run["execution_plan"]["mode"] == "rust")
            })
        })? {
            self.concordance(cx).await?;
        }
        if self.update(cx, |s, _, _| {
            s.analysis.key == "frequency_table" && s.analysis.plot_size() > 1
        })? {
            self.click("result-bars", 1, cx)?;
            ensure!(
                self.update(cx, |s, _, _| s.grid.items.selected.is_some_and(|i| i > 0))?,
                "click on rank did not change selection"
            );
        }
        for (key, label) in [
            ("term_year_table", "trend"),
            ("cooccurrence_table", "network"),
            ("clustering_result", "scatter"),
            ("document_group_summary", "document-groups"),
            ("institution_group_summary", "institution-groups"),
            ("topic_summary_table", "topics"),
            ("audit_table", "audit"),
        ] {
            if self.update(cx, |s, _, _| {
                s.project()
                    .is_some_and(|pr| pr.result_keys().contains(&key))
            })? {
                self.update(cx, |s, w, cx| s.choose_result(key.to_owned(), w, cx))?;
                self.frame(label, cx).await?;
                if key == "cooccurrence_table"
                    && self.update(cx, |s, _, _| {
                        s.evidence_target().is_some()
                            && s.project().is_some_and(|p| p.name == "城市与知识流动")
                    })?
                {
                    self.saved_network(cx).await?;
                    self.key("ctrl-e", cx)?;
                    self.frame("pair-context", cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                            |v| v.data.target.second.is_some() && !v.data.documents.is_empty()
                        ))?,
                        "pair context missing"
                    );
                    self.key("escape", cx)?;
                    self.ready(cx).await?;
                }
                ensure!(
                    self.update(cx, |s, _, _| {
                        let expected = s
                            .project()
                            .unwrap()
                            .result_counts
                            .get(key)
                            .copied()
                            .unwrap_or_default();
                        expected > 12_000
                            || s.record_count() == expected
                            || s.project().unwrap().name != "城市与知识流动"
                    })?,
                    "small chart table was not fully loaded: {key}"
                );
            }
        }
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("mini-results", cx).await?;
        self.update(cx, |s, w, cx| s.export_form(w, cx))?;
        self.frame("export", cx).await?;
        self.key("escape", cx)?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.audit_views(cx).await?;
        Ok(())
    }
}
