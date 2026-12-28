//! The guided path writes through the same dictionary commands as the editor.
//! Only a matching, enabled project sheet can complete a lesson.
use crate::{Context, Op, Page, Studio, Value, Window, field, json, model::Sheet, rows};

const KIND: &str = "phrase_lexicon";
const LESSONS: [(&str, &str); 3] = [
    ("交通短语", "轨道交通"),
    ("专利短语", "液冷板"),
    ("机构研究短语", "雨水花园"),
];

pub(crate) fn table_name(course: usize) -> &'static str {
    LESSONS.get(course).map_or("", |&(table, _)| table)
}

pub(crate) fn phrase(course: usize) -> &'static str {
    LESSONS.get(course).map_or("", |&(_, term)| term)
}

pub(crate) fn table_hint(course: usize) -> String {
    format!(
        "点右上角「新建词表」，类型选「短语保护」，名称填「{}」，点「创建」。",
        table_name(course)
    )
}

pub(crate) fn phrase_hint(course: usize) -> String {
    format!(
        "选中「{}」，点「添加词条」，填入「{}」，保持启用，点「保存词条」，让分词保留完整短语。",
        table_name(course),
        phrase(course)
    )
}

fn matching_sheet<'a>(sheets: &'a [Sheet], selected: &str, course: usize) -> Option<&'a Sheet> {
    let name = table_name(course);
    sheets
        .iter()
        .filter(|s| !name.is_empty() && s.name == name && s.editable && !s.built_in)
        .max_by_key(|s| (s.enabled, s.id == selected))
}

// Check the actual entries. A nonempty sheet might contain only unrelated
// words, or the same source mapped to another spelling.
pub(super) enum Phrase<'a> {
    Active,
    Disabled(&'a Value),
    Absent,
    Conflict,
    Unloaded,
}

fn inspect<'a>(sheet: &Sheet, loaded: &'a Value, word: &str) -> Phrase<'a> {
    if loaded["id"] != sheet.id || loaded["kind"] != KIND || !loaded["entries"].is_array() {
        return if sheet.entry_count == 0 {
            Phrase::Absent
        } else {
            Phrase::Unloaded
        };
    }
    let mut disabled = None;
    let mut active = false;
    for row in rows(&loaded["entries"])
        .iter()
        .filter(|e| e["source"] == word)
    {
        let target = field(row, "target");
        let keeps_word = target.is_empty() || target == word;
        if row["enabled"] == true {
            if !keeps_word {
                return Phrase::Conflict;
            }
            active = true;
        } else if keeps_word {
            disabled = Some(row);
        }
    }
    if active {
        Phrase::Active
    } else {
        disabled.map_or(Phrase::Absent, Phrase::Disabled)
    }
}

impl Studio {
    fn lesson_sheet(&self, course: usize) -> Option<&Sheet> {
        let sheets = &self.project()?.dictionary_set.collections.get(KIND)?.tables;
        matching_sheet(sheets, &self.dict.table, course)
    }

    pub(super) fn practice_table_exists(&self, course: usize) -> bool {
        self.lesson_sheet(course).is_some()
    }

    pub(super) fn practice_phrase(&self, course: usize) -> Phrase<'_> {
        self.lesson_sheet(course)
            .filter(|sheet| sheet.enabled)
            .map_or(Phrase::Unloaded, |sheet| {
                inspect(sheet, &self.dict.loaded, phrase(course))
            })
    }

    pub(super) fn practice_sheet_selected(&self, course: usize) -> bool {
        self.dict.kind == KIND
            && self
                .lesson_sheet(course)
                .is_some_and(|s| s.enabled && s.id == self.dict.table)
    }

    pub(crate) fn coach_has_table(&self, course: usize) -> bool {
        self.lesson_sheet(course).is_some_and(|s| s.enabled)
    }

    pub(crate) fn coach_has_phrase(&self, course: usize) -> bool {
        matches!(self.practice_phrase(course), Phrase::Active)
    }

    fn lesson_edit(&mut self, data: Value, w: &mut Window, cx: &mut Context<Self>) {
        self.dict.kind = KIND.into();
        self.dict.table = field(&data, "table_id").to_owned();
        self.dict.loaded = Default::default();
        // Submit before navigating so go() cannot start a competing LoadTable.
        // The EditTable reply selects the saved ID and loads the full sheet.
        self.send(Op::EditTable, data, w, cx);
        self.go(Page::Dictionary, w, cx);
    }

    pub(crate) fn coach_table(&mut self, course: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() || self.project().is_none() || table_name(course).is_empty() {
            return;
        }
        let change = match self.lesson_sheet(course) {
            Some(s) if s.enabled => {
                self.switch_dictionary(KIND.into(), s.id.clone(), w, cx);
                return;
            }
            Some(s) => json!({"kind":KIND, "operation":"enable", "table_id":s.id, "enabled":true}),
            None => {
                json!({"kind":KIND, "operation":"create", "name":table_name(course), "enabled":true})
            }
        };
        self.lesson_edit(change, w, cx);
    }

    pub(crate) fn coach_phrase(&mut self, course: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(sheet) = self.lesson_sheet(course).filter(|s| s.enabled) else {
            self.coach_table(course, w, cx);
            return;
        };
        let word = phrase(course);
        let change = match inspect(sheet, &self.dict.loaded, word) {
            Phrase::Active => {
                self.go(Page::Dictionary, w, cx);
                return;
            }
            Phrase::Unloaded => {
                self.switch_dictionary(KIND.into(), sheet.id.clone(), w, cx);
                self.notice.attention("正在读取已有词条。");
                return;
            }
            Phrase::Conflict => {
                self.go(Page::Dictionary, w, cx);
                self.notice
                    .attention(format!("「{word}」已有不同目标词，请先核对原规则。"));
                return;
            }
            Phrase::Disabled(row) => {
                let mut entry = row.clone();
                entry["enabled"] = true.into();
                json!({"kind":KIND, "operation":"update", "table_id":sheet.id,
                    "entry_id":row["id"], "entries":[entry]})
            }
            Phrase::Absent => json!({"kind":KIND, "operation":"append", "table_id":sheet.id,
                "entries":[{"source":word,"enabled":true}]}),
        };
        self.lesson_edit(change, w, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(id: &str) -> Sheet {
        Sheet {
            id: id.into(),
            name: table_name(0).into(),
            description: String::new(),
            editable: true,
            enabled: true,
            built_in: false,
            entry_count: 1,
        }
    }

    #[test]
    fn lessons_name_the_same_sheet_and_word_in_both_paths() {
        let examples = [
            include_str!("../../../../resources/coach/transport.csv"),
            include_str!("../../../../resources/coach/patents.csv"),
            include_str!("../../../../resources/coach/institutions.csv"),
        ];
        for (course, (table, word)) in LESSONS.into_iter().enumerate() {
            // Every lesson needs evidence in the title and the abstract of a
            // single document to demonstrate term vs. document frequency.
            assert!(examples[course].lines().skip(1).any(|line| {
                let mut cells = line.split(',').skip(1);
                cells.next().is_some_and(|s| s.contains(word))
                    && cells.next().is_some_and(|s| s.contains(word))
            }));
            assert!(table_hint(course).contains(table) && table_hint(course).contains("短语保护"));
            assert!(phrase_hint(course).contains(table) && phrase_hint(course).contains(word));
            for hint in [table_hint(course), phrase_hint(course)] {
                assert!((35..=55).contains(&hint.chars().count()), "{hint}");
            }
        }
        assert!(matching_sheet(&[], "", 0).is_none());
        let mut tables = [sheet("builtin"), sheet("project"), sheet("disabled")];
        tables[0].built_in = true;
        tables[2].enabled = false;
        assert_eq!(
            matching_sheet(&tables, "disabled", 0).unwrap().id,
            "project"
        );
        assert!(matching_sheet(&tables, "", 1).is_none());
        assert!(matching_sheet(&tables, "", usize::MAX).is_none());
    }

    #[test]
    fn evidence_must_come_from_the_lesson_sheet_without_rewriting_the_term() {
        let mut table = sheet("lesson");
        let word = phrase(0);
        let mut loaded = json!({"id":"other","kind":KIND,
            "entries":[{"id":"x", "source":word, "enabled":true}]});
        assert!(matches!(inspect(&table, &loaded, word), Phrase::Unloaded));
        loaded["id"] = json!("lesson");
        assert!(matches!(inspect(&table, &loaded, word), Phrase::Active));
        loaded["entries"][0]["target"] = json!("地铁");
        assert!(matches!(inspect(&table, &loaded, word), Phrase::Conflict));
        loaded["entries"]
            .as_array_mut()
            .unwrap()
            .insert(0, json!({"id":"y","source":word,"enabled":true}));
        assert!(matches!(inspect(&table, &loaded, word), Phrase::Conflict));
        loaded["entries"].as_array_mut().unwrap().remove(0);
        loaded["entries"][0]["target"] = Value::Null;
        loaded["entries"][0]["enabled"] = false.into();
        assert!(
            matches!(inspect(&table, &loaded, word), Phrase::Disabled(row) if row["id"] == "x")
        );
        assert!(matches!(
            inspect(&table, &loaded, phrase(1)),
            Phrase::Absent
        ));
        table.entry_count = 0;
        assert!(matches!(
            inspect(&table, &Value::Null, word),
            Phrase::Absent
        ));
    }
}
