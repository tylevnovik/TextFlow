//! Anchors resolve the same sheet IDs and source records as user clicks.
//! Revealing a filtered list row never changes the query or the selection.
use super::*;

fn entry_anchor(index: usize) -> String {
    format!("dict-entry-{index}")
}

impl DictionaryState {
    pub(super) fn current_loaded(&self) -> bool {
        !self.table.is_empty()
            && self.loaded["kind"] == self.kind
            && self.loaded["id"] == self.table
    }

    fn entry_target(&self, entry: &Value, selection: &Selection, query: &str) -> Option<String> {
        let id = field(entry, "id");
        if id.is_empty()
            || !self.current_loaded()
            || self.loaded["built_in"] == true
            || self.loaded["editable"] != true
        {
            return None;
        }
        let index = rows(&self.loaded["entries"])
            .iter()
            .position(|row| row["id"] == id)?;
        if selection.position(index).is_none() {
            return (!query.is_empty()).then(|| "dict-clear-query".into());
        }
        Some(if selection.selected == Some(index) {
            "edit-entry".into()
        } else {
            entry_anchor(index)
        })
    }
}

impl Studio {
    pub(crate) fn guide_sheet_target(&self, kind: &str, id: &str) -> Option<String> {
        if self.busy.is_some() || self.page != Page::Dictionary {
            return None;
        }
        let sheets = &self.project()?.dictionary_set.collections.get(kind)?.tables;
        let sheet = sheets.iter().find(|sheet| sheet.id == id)?;
        if let Some(finder) = &self.find {
            return finder.sheet_target(kind, id);
        }
        if self.dict.kind != kind || self.dict.table != id || !self.dict.current_loaded() {
            return Some("find-all".into());
        }
        (!sheet.enabled).then(|| "dict-enable".into())
    }

    pub(crate) fn guide_entry_target(&self, entry: &Value) -> Option<String> {
        if self.busy.is_some() || self.page != Page::Dictionary || self.grid.job.is_some() {
            return None;
        }
        self.dict.entry_target(entry, &self.grid.items, &self.query)
    }

    pub(crate) fn reveal_dictionary_target(&self, id: &str) {
        if let Some(finder) = &self.find {
            if let Some(i) = id.strip_prefix("find-sheet-").and_then(|n| n.parse().ok()) {
                finder.reveal_sheet(i);
            }
        } else if self.page == Page::Dictionary
            && let Some(i) = id.strip_prefix("dict-entry-").and_then(|n| n.parse().ok())
        {
            self.grid.reveal_record(i);
        }
    }

    pub(crate) fn mark_dictionary_entry(&self, row: Stateful<Div>, index: usize) -> Stateful<Div> {
        let row = row.relative();
        let id = entry_anchor(index);
        #[cfg(feature = "capture")]
        let row = {
            let probe = id.clone();
            row.child(
                canvas(
                    move |b, w, cx| {
                        gpui_liquid_glass::capture::record(
                            &probe,
                            &[b.intersect(&w.content_mask().bounds)],
                            cx,
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
        };
        self.orb_mark(row, coach::Subject::Control(id.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::{DictionaryState, Selection, json};

    #[test]
    fn guide_uses_source_record_after_sort_and_never_changes_filters_or_selection() {
        let mut state = DictionaryState {
            kind: "phrase_lexicon".into(),
            table: "a".into(),
            loaded: json!({
                "kind":"phrase_lexicon","id":"a","editable":true,"entries":[
                    {"id":"x","source":"相同","enabled":true},
                    {"id":"y","source":"相同","enabled":false}
                ]
            })
            .into(),
            ..Default::default()
        };
        let entry = state.loaded["entries"][1].clone();
        let mut selection = Selection::default();
        selection.visible = vec![1, 0];
        selection.select_at(1);
        assert_eq!(
            state.entry_target(&entry, &selection, "").as_deref(),
            Some("dict-entry-1")
        );
        assert_eq!(selection.selected, Some(0));
        selection.select_at(0);
        assert_eq!(
            state.entry_target(&entry, &selection, "").as_deref(),
            Some("edit-entry")
        );
        selection.visible = vec![0];
        selection.select_at(0);
        assert_eq!(
            state.entry_target(&entry, &selection, "筛选").as_deref(),
            Some("dict-clear-query")
        );
        assert_eq!(selection.visible, [0]);
        state.table = "b".into();
        assert!(state.entry_target(&entry, &selection, "筛选").is_none());
    }
}
