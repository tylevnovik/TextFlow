//! Compile project table selection and ephemeral overlays into the exact
//! sequence saved in the stand-alone request. Never mutate project entries.
mod routing;
use super::super::recovery::Failures;
use super::Plan;
use crate::{
    model::{field, rows},
    quick,
};
use anyhow::{Context, Result, ensure};
pub(in crate::native::pipeline) use routing::Routing;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    ops::Range,
};
use textflow_compute::{Kind, Rule};

fn selected(cfg: &Value) -> HashSet<String> {
    let mut values = rows(&cfg["selected_table_ids"])
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect::<HashSet<_>>();
    if values.is_empty() {
        values.extend(
            field(cfg, "selected_table_ids_text")
                .split([',', '，', '\n'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase),
        );
    }
    values
}

fn overlays(cfg: &Value) -> Result<Vec<Rule>> {
    let mut data = rows(&cfg["overlay_rows"]).to_vec();
    if data.is_empty() {
        for (i, line) in field(cfg, "overlay_rows_text").lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let parts = line.split('|').map(str::trim).collect::<Vec<_>>();
            ensure!(
                (3..=4).contains(&parts.len()),
                "第 {} 行临时规则格式有误，请用 类型|原词|替换词|true",
                i + 1
            );
            let enabled = match parts
                .get(3)
                .copied()
                .unwrap_or("true")
                .to_ascii_lowercase()
                .as_str()
            {
                "" | "true" => true,
                "false" => false,
                _ => anyhow::bail!("第 {} 行需要填写 true 或 false", i + 1),
            };
            data.push(json!({"kind":parts[0],"source":parts[1],"target":(!parts[2].is_empty()).then_some(parts[2]),"enabled":enabled}));
        }
    }
    data.into_iter()
        .enumerate()
        .map(|(i, row)| {
            let mut rule: Rule = serde_json::from_value(row)
                .with_context(|| format!("第 {} 条临时规则的类型或参数无效", i + 1))?;
            rule.source = rule.source.trim().to_string();
            ensure!(!rule.source.is_empty(), "第 {} 条临时规则的原词为空", i + 1);
            rule.id = format!("runtime-{}-{}", rule.kind.name(), i + 1);
            Ok(rule)
        })
        .collect()
}

type Spans = Vec<Range<usize>>;
// 16 MiB of interval endpoints on a 64-bit host. Check both the compressed
// index and the expanded options before cloning a many-route selection.
const MAX_SPANS: usize = 1 << 20;
#[derive(Debug, Default)]
pub(in crate::native::pipeline) struct Windows {
    selections: Vec<Spans>,
    routes: Vec<usize>,
    size: usize,
}
impl Windows {
    fn append(&mut self, i: usize, range: Range<usize>) -> Result<()> {
        let spans = &mut self.selections[i];
        if let Some(last) = spans.last_mut()
            && last.end == range.start
        {
            last.end = range.end;
        } else {
            ensure!(self.size < MAX_SPANS, "词表选区过多，请合并分表或分开运行");
            self.size += 1;
            spans.push(range);
        }
        Ok(())
    }
    pub(in crate::native::pipeline) fn bind(
        &self,
        options: &mut textflow_compute::Options,
    ) -> Result<()> {
        if self.routes.is_empty() {
            return Ok(());
        }
        ensure!(
            self.routes.len() == 1 + options.text_routes.len(),
            "词表快照与分词路径数不同"
        );
        let copies = std::iter::once(&*options)
            .chain(options.text_routes.iter().map(|r| &r.options))
            .zip(&self.routes)
            .fold(0usize, |n, (o, &i)| {
                n.saturating_add(
                    self.selections[i]
                        .len()
                        .saturating_mul(o.analysis_passes.len() + 1),
                )
            });
        ensure!(
            copies <= MAX_SPANS,
            "分词路径与分析轮次展开后词表选区过多，请合并分表或分开运行"
        );
        let assign = |o: &mut textflow_compute::Options, i: usize| {
            o.dictionary_spans = Some(self.selections[i].clone());
            for pass in &mut o.analysis_passes {
                pass.options.dictionary_spans = Some(self.selections[i].clone());
            }
        };
        assign(options, self.routes[0]);
        for (r, &i) in options.text_routes.iter_mut().zip(&self.routes[1..]) {
            assign(&mut r.options, i);
        }
        Ok(())
    }
}

#[derive(Default)]
struct Recipe {
    regex: bool,
    selected: HashSet<String>,
    overlay: Option<usize>,
    filter_overlay: bool,
}
impl Recipe {
    fn table(&self, kind: &str, id: &str) -> bool {
        (self.regex || kind != "regex_rules")
            && (self.selected.is_empty()
                || self.selected.contains(kind)
                || self.selected.contains(id))
    }
    fn accepts(&self, source: usize, rule: &Rule) -> bool {
        self.overlay == Some(source)
            && (self.regex || rule.kind != Kind::RegexRules)
            && (!self.filter_overlay
                || self.table(
                    rule.kind.name(),
                    &format!("runtime-overlay-{}", rule.kind.name()),
                ))
    }
}
struct Selection {
    tables: HashSet<String>,
    recipes: Vec<Recipe>,
    routes: Vec<usize>,
    // The index of the recipe's overlay is retained for assigning each row.
    extra: Vec<(usize, Rule)>,
}
impl Plan {
    /// Project-specific IDs in a copied template must not silently produce
    /// a no-rule run. A kind remains a valid selector with zero active rows.
    pub(in crate::native::pipeline) fn invalid_tables(
        &self,
        catalog: impl Iterator<Item = (String, bool)>,
    ) -> Failures {
        if !self.has("select_dictionary_tables") {
            return Failures::new();
        }
        let available = catalog
            .map(|(id, on)| (id.to_lowercase(), on))
            .collect::<BTreeMap<_, _>>();
        let mut errors = Failures::new();
        for n in self
            .ordered()
            .filter(|n| n.node_type == "select_dictionary_tables")
        {
            let known = |id: &str| serde_json::from_value::<Kind>(Value::String(id.into())).is_ok();
            let overlay = self
                .producer_of(n, "dictionary_set_in")
                .is_some_and(|(n, _)| n.node_type == "overlay_dictionary_rules");
            let mut ids = selected(&n.config).into_iter().collect::<Vec<_>>();
            ids.sort();
            for id in ids {
                if known(&id) || (overlay && id.strip_prefix("runtime-overlay-").is_some_and(known))
                {
                    continue;
                }
                let reason = match available.get(&id) {
                    Some(true) => continue,
                    Some(false) => "已停用",
                    None => "在本项目中不存在",
                };
                errors.insert(n.node_id.clone(),format!("「{}」指定的分表「{}」{reason}。请从本项目重新选择词表，或在词表中心启用它。",n.label,id.chars().take(64).collect::<String>()));
                break;
            }
        }
        errors
    }
    pub(in crate::native::pipeline) fn dictionary_failures(
        &self,
        db: &Connection,
    ) -> Result<Failures> {
        let mut failures = self.invalid_overlays();
        if self.has("select_dictionary_tables") {
            let mut query = db.prepare("SELECT table_id,enabled FROM dictionary_tables")?;
            let catalog = query
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            failures.extend(self.invalid_tables(catalog.into_iter()));
        }
        Ok(failures)
    }
    pub(in crate::native::pipeline) fn invalid_overlays(&self) -> Failures {
        if !self.has("overlay_dictionary_rules") {
            return Failures::new();
        }
        let (recipes, _) = self.recipes();
        self.ordered()
            .filter(|n| n.node_type == "overlay_dictionary_rules")
            .filter_map(|n| {
                let result = overlays(&n.config).and_then(|rules| {
                    let source = self.indices[&n.node_id];
                    for r in rules.iter().filter(|r| {
                        r.enabled
                            && r.kind == Kind::RegexRules
                            && recipes.iter().any(|p| p.accepts(source, r))
                    }) {
                        textflow_compute::validate_pattern(
                            &r.source,
                            r.target.as_deref().unwrap_or_default(),
                        )
                        .with_context(|| format!("{} 的正则表达式不可用", r.id))?;
                    }
                    Ok(())
                });
                result
                    .err()
                    .map(|error| (n.node_id.clone(), format!("「{}」{error:#}", n.label)))
            })
            .collect()
    }
    pub(in crate::native::pipeline) fn dictionary_paths(&self) -> Vec<&[String]> {
        if self.streams.owners.is_empty() {
            let source = self
                .node("tokenize")
                .or_else(|| self.node("normalize_text"));
            return vec![source.map_or(&[], |n| self.dictionaries.for_node(&n.node_id))];
        }
        self.streams
            .owners
            .iter()
            .map(|&(end, _)| self.dictionaries.for_node(&self.graph.nodes[end].node_id))
            .collect()
    }
    // Two consumers of the same overlay may enable different normalization
    // steps. Loading and validating regex must follow the accepting route.
    pub(in crate::native::pipeline) fn dictionary_scopes(&self) -> Vec<(&[String], bool)> {
        let regex = std::iter::once(self.options.apply_regex_rules).chain(
            self.options
                .text_routes
                .iter()
                .map(|r| r.options.apply_regex_rules),
        );
        self.dictionary_paths().into_iter().zip(regex).collect()
    }
    fn recipes(&self) -> (Vec<Recipe>, Vec<usize>) {
        let mut recipes = vec![];
        let mut known = BTreeMap::new();
        let mut routes = vec![];
        for (path, regex) in self.dictionary_scopes() {
            if let Some(&index) = known.get(&(path, regex)) {
                routes.push(index);
                continue;
            }
            known.insert((path, regex), recipes.len());
            routes.push(recipes.len());
            let mut recipe = Recipe {
                regex,
                ..Default::default()
            };
            for id in path {
                let i = self.indices[id];
                let n = &self.graph.nodes[i];
                match n.node_type.as_str() {
                    "select_dictionary_tables" => {
                        recipe.selected = selected(&n.config);
                        recipe.filter_overlay = recipe.overlay.is_some();
                    }
                    "overlay_dictionary_rules" => {
                        recipe.overlay = Some(i);
                    }
                    _ => {}
                }
            }
            recipes.push(recipe);
        }
        (recipes, routes)
    }
    fn selected_dictionaries(&self) -> Result<Selection> {
        let (recipes, routes) = self.recipes();
        let mut extra = BTreeMap::new();
        let mut tables = HashSet::new();
        let mut all = false;
        for recipe in &recipes {
            if let Some(i) = recipe.overlay
                && let std::collections::btree_map::Entry::Vacant(entry) = extra.entry(i)
            {
                let n = &self.graph.nodes[i];
                entry.insert(
                    overlays(&n.config).context(super::super::check::At(n.node_id.clone()))?,
                );
            }
            all |= recipe.selected.is_empty();
            tables.extend(recipe.selected.iter().cloned());
        }
        if all {
            tables.clear();
        }
        let extra = extra
            .into_iter()
            .flat_map(|(source, rules)| rules.into_iter().map(move |rule| (source, rule)))
            .filter(|(source, r)| r.enabled && recipes.iter().any(|s| s.accepts(*source, r)))
            .collect();
        Ok(Selection {
            tables,
            recipes,
            routes,
            extra,
        })
    }
    pub(in crate::native::pipeline) fn rule_selection(
        &self,
    ) -> Result<(HashSet<String>, Vec<Rule>)> {
        let selection = self.selected_dictionaries()?;
        Ok((
            selection.tables,
            selection.extra.into_iter().map(|(_, r)| r).collect(),
        ))
    }

    pub(in crate::native::pipeline) fn rules(
        &self,
        db: &Connection,
        control: &textflow_compute::RunControl,
    ) -> Result<(Vec<Rule>, Windows)> {
        if !self.has("dictionary_input") {
            return Ok((vec![], Windows::default()));
        }
        let Selection {
            tables,
            recipes,
            routes,
            extra,
        } = self.selected_dictionaries()?;
        let regex = self.options.uses_regex_rules();
        if recipes.len() == 1 {
            let mut rules = quick::selected_rules(db, regex, &tables, control)?;
            rules.extend(extra.into_iter().map(|(_, rule)| rule));
            return Ok((rules, Windows::default()));
        }
        let mut scopes = Windows {
            selections: vec![vec![]; recipes.len()],
            routes,
            size: 0,
        };
        let enabled = |kind: &str, table: &str| {
            let table = table.to_lowercase();
            recipes.iter().any(|recipe| recipe.table(kind, &table))
        };
        let mut rules = quick::indexed_rules(db, regex, enabled, control, |kind, table, range| {
            let table = table.to_lowercase();
            for (i, recipe) in recipes.iter().enumerate() {
                if recipe.table(kind, &table) {
                    scopes.append(i, range.clone())?;
                }
            }
            Ok(())
        })?;
        for (source, rule) in extra {
            let start = rules.len();
            if start.is_multiple_of(256) {
                control.check()?;
            }
            for (i, recipe) in recipes.iter().enumerate() {
                if recipe.accepts(source, &rule) {
                    scopes.append(i, start..start + 1)?;
                }
            }
            rules.push(rule);
        }
        Ok((rules, scopes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adjacent_ranges_are_one_selection_and_overflow_stops_before_copy() -> Result<()> {
        let mut w = Windows {
            selections: vec![vec![]],
            routes: vec![0],
            size: MAX_SPANS - 1,
        };
        w.append(0, 0..100)?;
        w.append(0, 100..200)?;
        assert!(w.append(0, 300..301).is_err());
        let mut o = textflow_compute::Options::default();
        w.bind(&mut o)?;
        let spans = o.dictionary_spans.unwrap();
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0], 0..200);
        Ok(())
    }
    #[test]
    fn structured_and_multiline_edits_respect_precedence_and_ids() -> Result<()> {
        assert_eq!(
            selected(
                &json!({"selected_table_ids":["Private-CN"],"selected_table_ids_text":"other"})
            ),
            HashSet::from(["private-cn".to_owned()])
        );
        assert_eq!(
            selected(&json!({"selected_table_ids_text":" A, b\r\nA，C"})).len(),
            3
        );
        let rules = overlays(
            &json!({"overlay_rows_text":"stopwords| one ||false\nstandard_terms|LLM|语言模型|true"}),
        )?;
        assert!(!rules[0].enabled);
        assert_eq!(rules[1].id, "runtime-standard_terms-2");
        assert_eq!(rules[1].target.as_deref(), Some("语言模型"));
        let data = overlays(
            &json!({"overlay_rows":[{"kind":"regex_rules","source":"a|b","target":"c"}]}),
        )?;
        assert_eq!(data[0].source, "a|b");
        assert!(overlays(&json!({"overlay_rows_text":"unknown|bar|"})).is_err());
        Ok(())
    }
}
