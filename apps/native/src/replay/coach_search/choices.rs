//! A suggestion must populate the same switch or picker the user edits.
//! Only Apply may change the draft, and the saved copy must stay untouched.
use super::*;

struct ChoiceCase {
    node: &'static str,
    add: &'static str,
    request: &'static str,
    key: &'static str,
    probe: &'static str,
    dependent: &'static str,
    original: Value,
    proposed: Value,
    labels: (&'static str, &'static str),
}

impl Host {
    pub(super) async fn search_choices(&self, cx: &mut AsyncApp) -> Result<()> {
        let saved = self
            .update(cx, |s, _, _| s.ws.workflow().cloned())?
            .context("missing saved workflow copy")?;
        ensure!(saved.nodes.is_empty(), "expected an empty workflow copy");
        // Undo the numeric edit and the insertion made by the preceding test.
        self.undo_choice_node("min_term_frequency", &json!(1), &saved, cx)
            .await?;
        for case in [
            ChoiceCase {
                node: "tokenize",
                add: "添加切词",
                request: "切词 生成 n-gram 设为 开启",
                key: "enable_ngrams",
                probe: "form-switch-enable_ngrams",
                dependent: "ngram_max",
                original: json!(false),
                proposed: json!(true),
                labels: ("关闭", "开启"),
            },
            ChoiceCase {
                node: "keyword_extraction",
                add: "添加关键词提取",
                request: "关键词提取 提取算法 设为 TextRank · 词语共现",
                key: "keyword_method",
                probe: "form-select-keyword_method",
                dependent: "rank_window",
                original: json!("engine"),
                proposed: json!("textrank"),
                labels: ("引擎默认 · TF-IDF", "TextRank · 词语共现"),
            },
        ] {
            self.choice_request(&case, &saved, cx).await?;
        }
        Ok(())
    }

    async fn choice_request(
        &self,
        case: &ChoiceCase,
        saved: &Workflow,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.search_choice(case.add, 2, cx).await?;
        self.search_click(cx).await?;
        let original = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        ensure!(
            original.nodes.len() == 1
                && original.nodes[0].node_type == case.node
                && original.nodes[0].config[case.key] == case.original,
            "expected a new {} with default {}",
            case.node,
            case.key
        );
        if case.node == "tokenize" {
            self.pending_ngram(&original, cx).await?;
        }
        let hint = format!(
            "原值为 {}，已预填 {}。核对后点「应用修改」。",
            case.labels.0, case.labels.1
        );
        for (action, button) in [
            ("locate", "coach-locate"),
            ("cancel", "coach-do"),
            ("apply", "coach-do"),
        ] {
            self.search_choice(case.request, 0, cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft == original)?,
                "choosing {} modified the graph",
                case.request
            );
            capture::checked_click(self.h, button, 0, (24., 16.), cx)?;
            self.frame(&format!("search-{}-{action}", case.key), cx)
                .await?;
            let marker = self.visible_target(&format!("form-coach-{}", case.key), 0, cx)?;
            let control = self.visible_target(case.probe, 0, cx)?;
            let prefill = button == "coach-do";
            use textflow_core::workflow::parameter_tier;
            let current_level = parameter_tier(case.node, case.key);
            let child_level = parameter_tier(case.node, case.dependent);
            let value = string(if prefill {
                &case.proposed
            } else {
                &case.original
            });
            ensure!(
                marker.contains(&control.center())
                    && self.update(cx, |s, w, cx| s.graph.draft == original
                        && s.ws.workflow() == Some(saved)
                        && s.editor.as_ref().is_some_and(|editor| {
                            editor.error.is_none()
                                && editor.coach_destination(w, cx).is_some_and(
                                    |(item, dependency)| {
                                        !dependency && item.key == case.key && item.value == value
                                    },
                                )
                                && editor.coach_hint() == prefill.then_some(hint.as_str())
                                && editor.visible_keys().contains(&case.dependent)
                                    == (prefill && child_level <= current_level)
                        }))?,
                "{action} did not show the expected control, value {value} and hint for {}",
                case.request
            );
            if prefill && child_level > current_level {
                self.click(child_level.id(), 0, cx)?;
                self.frame(&format!("search-{}-dependent-{action}", case.key), cx)
                    .await?;
                ensure!(
                    self.update(cx, |s, _, _| s.graph.draft == original
                        && s.ws.workflow() == Some(saved)
                        && s.editor
                            .as_ref()
                            .is_some_and(|editor| editor.error.is_none()
                                && editor.visible_keys().contains(&case.dependent)))?,
                    "revealing the dependent parameter changed the draft or hid {}",
                    case.dependent
                );
                self.click(current_level.id(), 0, cx)?;
                self.ready(cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s
                        .editor
                        .as_ref()
                        .is_some_and(|e| !e.visible_keys().contains(&case.dependent)))?,
                    "returning to the requested level did not restore visibility"
                );
            }
            if action == "apply" {
                self.submit(cx).await?;
            } else {
                self.key("escape", cx)?;
                self.ready(cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.editor.is_none()
                        && s.graph.draft == original)?,
                    "cancelling {} wrote the proposal to the draft",
                    case.request
                );
            }
        }
        let mut expected = original;
        expected.nodes[0].config[case.key] = case.proposed.clone();
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && s.graph.dirty
                && s.graph.draft == expected
                && s.ws.workflow() == Some(saved))?,
            "applying {} must change only the requested parameter",
            case.request
        );
        self.undo_choice_node(case.key, &case.original, saved, cx)
            .await
    }

    async fn pending_ngram(&self, original: &Workflow, cx: &mut AsyncApp) -> Result<()> {
        ensure!(
            original.nodes[0].config["ngram_max"] == 2,
            "the n-gram example must start at 2"
        );
        self.do_task("切词 最大 n-gram 设为 4", cx).await?;
        self.frame("search-wait-for-ngrams", cx).await?;
        ensure!(
            self.update(cx, |s, w, cx| s.graph.draft == *original
                && s.editor.as_ref().is_some_and(|editor| {
                    editor
                        .coach_destination(w, cx)
                        .is_some_and(|(item, dependency)| {
                            dependency && item.key == "enable_ngrams" && item.value == "false"
                        })
                        && editor.coach_hint().is_some_and(|h| h.contains("预填「4」"))
                        && !editor.visible_keys().contains(&"ngram_max")
                        && editor
                            .line_input("ngram_max")
                            .is_some_and(|input| input.read(cx).value().as_str() == "2")
                }))?,
            "a hidden parameter or its prerequisite was changed without permission"
        );
        capture::checked_click(self.h, "form-switch-enable_ngrams", 0, (12., 12.), cx)?;
        self.frame("search-proposed-ngram-max", cx).await?;
        let marker = self.visible_target("form-coach-ngram_max", 0, cx)?;
        ensure!(
            marker.contains(&self.visible_target("form-input-ngram_max", 0, cx)?.center())
                && self.update(cx, |s, w, cx| s.graph.draft == *original
                    && s.editor.as_ref().is_some_and(|editor| {
                        editor
                            .coach_hint()
                            .is_some_and(|h| h.contains("原值为 2，已预填 4"))
                            && editor.line_input("ngram_max").is_some_and(|input| {
                                input.focus_handle(cx).is_focused(w)
                                    && input.read(cx).value().as_str() == "4"
                            })
                    }))?,
            "enabling n-grams did not reveal the pending value 4"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && s.graph.draft == *original)?,
            "cancelling the pending edit wrote the switch or number to the graph"
        );
        Ok(())
    }

    async fn undo_choice_node(
        &self,
        key: &str,
        default: &Value,
        saved: &Workflow,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.dirty
                && s.graph.draft.nodes.len() == 1
                && s.graph.draft.nodes[0].config[key] == *default)?,
            "undo did not restore the original {key} on the new node"
        );
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.graph.dirty
                && s.graph.draft == *saved
                && s.ws.workflow() == Some(saved))?,
            "undoing the node did not restore the original workflow copy"
        );
        Ok(())
    }
}
