//! Translate the executor's effective settings to rows. No display strings
//! participate in the wire format. Unsupported legacy shapes keep the existing
//! lossless editor, and an unchanged table leaves the entire config alone.
use super::{CatalogEntry, Item, Value, field, json, model, rows};
use crate::{
    dictionary,
    forms::table::{Column, Spec},
};
use anyhow::{Result, ensure};
use std::collections::HashSet;

const ADDITIONAL: &str = "_additional_conditions";
const OPERATORS: &[(&str, &str)] = &[
    ("in", "属于任一"),
    ("not_in", "排除全部"),
    ("contains", "包含文本"),
    ("eq", "等于"),
    ("neq", "不等于"),
    ("gt", "大于"),
    ("gte", "大于或等于"),
    ("lt", "小于"),
    ("lte", "小于或等于"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Splits,
    Rules,
    Aliases,
    Conditions,
}

impl Format {
    fn for_field(node: &str, key: &str) -> Option<Self> {
        match (node, key) {
            ("split_corpus", "splits_text") => Some(Self::Splits),
            ("overlay_dictionary_rules", "overlay_rows_text") => Some(Self::Rules),
            (
                "normalize_metadata",
                "institution_aliases_text" | "country_aliases_text" | "category_aliases_text",
            ) => Some(Self::Aliases),
            ("filter_by_metadata", "conditions") => Some(Self::Conditions),
            _ => None,
        }
    }

    fn key(self, key: &str) -> &str {
        match self {
            Self::Splits => "splits",
            Self::Rules => "overlay_rows",
            _ => key,
        }
    }

    fn decode(self, key: &str, cfg: &Value) -> Option<Vec<Value>> {
        let name = self.key(key);
        if self != Self::Aliases && !rows(&cfg[name]).is_empty() {
            let mut records = rows(&cfg[name]).to_vec();
            for r in &mut records {
                if !r.is_object() {
                    return None;
                }
                match self {
                    Self::Splits if single(&r["name"]) && r["ratio"].is_number() => {}
                    Self::Rules
                        if model::DICTIONARIES.contains(&field(r, "kind"))
                            && single(&r["source"])
                            && (r["target"].is_null() || single(&r["target"]))
                            && r.get("enabled").is_none_or(Value::is_boolean) => {}
                    Self::Conditions
                        if single(&r["field"])
                            && r.get("operator")
                                .is_none_or(|op| op.as_str().is_some_and(valid_operator)) =>
                    {
                        read_values(r)?;
                        if !r["values"].is_array()
                            || rows(&r["values"]).iter().any(|v| {
                                v.is_object() || v.is_array() || (v.is_string() && !single(v))
                            })
                        {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
            return Some(records);
        }
        if self == Self::Conditions
            || (self != Self::Aliases
                && cfg.get(name).is_some_and(|v| !v.is_array() && !v.is_null()))
        {
            return None;
        }
        let mut text = optional_text(cfg, key)?;
        if self == Self::Splits && text.trim().is_empty() {
            text = "train:0.7\ntest:0.3";
        }
        text.lines().map(str::trim).filter(|s| !s.is_empty()).map(|line| match self {
            Self::Splits => {
                let (name, weight) = line.split_once([':', '：'])?;
                let weight = weight.trim().parse::<f64>().ok().filter(|n| n.is_finite())?;
                Some(json!({"name":name.trim(), "ratio":weight}))
            }
            Self::Rules => {
                let mut parts = line.split('|').map(str::trim);
                let kind = parts.next()?;
                let source = parts.next()?;
                let target = parts.next()?;
                let enabled = match parts.next().unwrap_or("").to_ascii_lowercase().as_str() {
                    "" | "true" => true,
                    "false" => false,
                    _ => return None,
                };
                if parts.next().is_some() || !model::DICTIONARIES.contains(&kind) {
                    return None;
                }
                Some(json!({"kind":kind, "source":source, "target":(!target.is_empty()).then_some(target), "enabled":enabled}))
            }
            Self::Aliases => {
                let separator = if line.contains('\t') { '\t' } else { '|' };
                let (source, target) = line.split_once(separator)?;
                if target.contains(separator) {
                    return None;
                }
                Some(json!({"source":source.trim(), "target":target.trim()}))
            }
            Self::Conditions => None,
        }).collect()
    }

    fn columns(self) -> (Vec<Column>, Value, &'static str) {
        use Column as C;
        match self {
            Self::Splits => (
                vec![C::line("name", "分组名称"), C::line("ratio", "相对权重")],
                json!({"name":"", "ratio":1}),
                "按权重占比分配文档。例如权重 7 和 3 对应 70% 和 30%。使用相同种子可复现。",
            ),
            Self::Rules => (
                vec![
                    C::pick(
                        "kind",
                        "规则类型",
                        126.,
                        model::DICTIONARIES
                            .iter()
                            .map(|k| (json!(k), dictionary::dictionary_label(k).to_owned()))
                            .collect(),
                    ),
                    C::line("source", "原词或正则"),
                    C::line("target", "目标词"),
                    C::pick(
                        "enabled",
                        "状态",
                        84.,
                        vec![(json!(true), "启用".into()), (json!(false), "停用".into())],
                    ),
                ],
                json!({"kind":"stopwords","source":"","target":null,"enabled":true}),
                "仅对本流程生效。同义词、近义词和标准词需填写目标词。",
            ),
            Self::Aliases => (
                vec![C::line("source", "原名称"), C::line("target", "统一名称")],
                json!({"source":"","target":""}),
                "按完整名称匹配。同一原名出现多次时，使用最后一行。",
            ),
            Self::Conditions => (
                vec![
                    C::suggest(
                        "field",
                        "字段名",
                        &[
                            ("year", "年份"),
                            ("institution", "机构"),
                            ("source", "来源"),
                            ("category_or_tag", "类别或标签"),
                            ("country_or_region", "国家或地区"),
                            ("title", "标题"),
                            ("author", "作者"),
                            ("language", "语言"),
                            ("keyword_field", "原始关键词"),
                            ("source_profile", "来源类型"),
                            ("doc_id", "文档编号"),
                            ("raw_text", "正文"),
                        ],
                    ),
                    C::pick(
                        "operator",
                        "匹配方式",
                        123.,
                        OPERATORS
                            .iter()
                            .map(|&(k, name)| (json!(k), name.into()))
                            .collect(),
                    ),
                    C::values("values", "筛选值"),
                ],
                json!({"field":"","operator":"in","values":[""]}),
                "各行需同时满足。可选常用字段或直接填字段名。用加号逐项添加值，等于、不等于和数值比较只用首值。",
            ),
        }
    }
}

fn optional_text<'a>(obj: &'a Value, key: &str) -> Option<&'a str> {
    match obj.get(key) {
        None | Some(Value::Null) => Some(""),
        Some(value) => value.as_str(),
    }
}

fn single(value: &Value) -> bool {
    value.as_str().is_some_and(|v| !v.contains(['\n', '\r']))
}

fn valid_operator(op: &str) -> bool {
    op.is_empty() || OPERATORS.iter().any(|&(key, _)| key == op)
}

// Match corpus::filter. An explicit list (even []) takes precedence over
// the text fallback, and a comma within a list entry belongs to the value.
fn read_values(r: &mut Value) -> Option<()> {
    if r["values"].is_null() {
        let text = optional_text(r, "values_text")?;
        let values = text
            .split([',', '，', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        r["values"] = json!(values);
    }
    Some(())
}

fn simple_filter(def: &CatalogEntry, cfg: &Value) -> bool {
    def.kind == "filter_by_metadata"
        && cfg
            .get("conditions")
            .is_none_or(|v| v.is_null() || v.as_array().is_some_and(Vec::is_empty))
}

pub(super) fn additional_conditions(def: &CatalogEntry, cfg: &Value) -> Option<Item> {
    if !simple_filter(def, cfg) {
        return None;
    }
    let (columns, blank, _) = Format::Conditions.columns();
    Some(
        Item::table(
            ADDITIONAL,
            "其他条件（可选）",
            Spec {
                key: ADDITIONAL.into(),
                columns,
                rows: Vec::new(),
                blank,
            },
        )
        .hint(
            "新增行需和上方条件同时满足。可选常用字段或直接填写。等于、不等于和数值比较只用首值。",
        ),
    )
}

pub(super) fn item(node: &str, key: &str, label: &str, cfg: &Value) -> Option<Item> {
    let format = Format::for_field(node, key)?;
    let rows = format.decode(key, cfg)?;
    let name = format.key(key);
    let (columns, blank, hint) = format.columns();
    Some(
        Item::table(
            name,
            label,
            Spec {
                key: name.into(),
                columns,
                rows,
                blank,
            },
        )
        .hint(hint),
    )
}

fn weights(records: &mut [Value]) -> Result<()> {
    let mut names = HashSet::new();
    let mut total = 0.;
    ensure!(!records.is_empty(), "请至少保留一个语料分组");
    for (i, r) in records.iter_mut().enumerate() {
        let at = i + 1;
        let name = field(r, "name").trim();
        ensure!(
            !name.is_empty() && single(&r["name"]),
            "第 {at} 行请填写分组名称"
        );
        ensure!(names.insert(name.to_owned()), "第 {at} 行的分组名称重复");
        let weight = r["ratio"]
            .as_f64()
            .or_else(|| field(r, "ratio").trim().parse().ok())
            .filter(|v| v.is_finite() && *v >= 0.)
            .ok_or_else(|| anyhow::anyhow!("第 {at} 行的权重需为非负数"))?;
        total += weight;
        if !r["ratio"].is_number() {
            r["ratio"] = json!(weight);
        }
    }
    ensure!(total.is_finite() && total > 0., "分组权重合计应为正数");
    Ok(())
}

fn rules(records: &[Value]) -> Result<()> {
    for (i, r) in records.iter().enumerate() {
        let at = i + 1;
        let kind = field(r, "kind");
        ensure!(
            model::DICTIONARIES.contains(&kind),
            "第 {at} 行请选择规则类型"
        );
        ensure!(
            single(&r["source"]) && !field(r, "source").trim().is_empty(),
            "第 {at} 行请填写原词或正则表达式"
        );
        ensure!(
            r.get("enabled").is_none_or(Value::is_boolean),
            "第 {at} 行请选择规则状态"
        );
        ensure!(
            r["target"].is_null() || single(&r["target"]),
            "第 {at} 行的目标词请使用单行文本"
        );
        ensure!(
            r["enabled"] == false
                || !dictionary::needs_target(kind)
                || !field(r, "target").trim().is_empty(),
            "第 {at} 行的{}需要目标词",
            dictionary::dictionary_label(kind)
        );
    }
    Ok(())
}

fn aliases(records: &[Value]) -> Result<Value> {
    let mut lines = Vec::with_capacity(records.len());
    for (i, r) in records.iter().enumerate() {
        let at = i + 1;
        let (old, new) = (field(r, "source").trim(), field(r, "target").trim());
        ensure!(
            !old.is_empty() && !new.is_empty(),
            "第 {at} 行请填写原名称和统一名称"
        );
        ensure!(
            ![old, new].iter().any(|s| s.contains(['\t', '\n', '\r'])),
            "第 {at} 行的名称不能含有制表符或换行符"
        );
        // The engine gives tabs precedence, so a literal pipe can be kept.
        let sep = if old.contains('|') || new.contains('|') {
            '\t'
        } else {
            '|'
        };
        lines.push(format!("{old}{sep}{new}"));
    }
    Ok(Value::String(lines.join("\n")))
}

fn conditions(records: &mut [Value], previous: &[Value]) -> Result<()> {
    ensure!(!records.is_empty(), "请至少保留一条筛选条件");
    for (i, r) in records.iter_mut().enumerate() {
        let at = format!("第 {} 行", i + 1);
        condition(r, &at)?;
        // Existing explicit empty strings can target missing metadata. A
        // fresh untouched input, however, would make contains("") match all.
        if rows(&r["values"])
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.trim().is_empty()))
        {
            ensure!(
                previous.iter().any(|old| old["field"] == r["field"]
                    && old["operator"] == r["operator"]
                    && old["values"] == r["values"]),
                "{at}请填写筛选值或移除空项"
            );
        }
    }
    Ok(())
}

fn numeric(op: &str) -> bool {
    matches!(op, "gt" | "gte" | "lt" | "lte")
}

fn condition(r: &mut Value, at: &str) -> Result<()> {
    ensure!(
        single(&r["field"]) && !field(r, "field").trim().is_empty(),
        "{at}请填写字段名"
    );
    ensure!(
        r.get("operator")
            .is_none_or(|op| op.as_str().is_some_and(valid_operator)),
        "{at}请选择匹配方式"
    );
    let values = rows(&r["values"]);
    ensure!(!values.is_empty(), "{at}请至少保留一个筛选值");
    ensure!(
        values
            .iter()
            .all(|v| v.is_null() || v.is_boolean() || v.is_number() || single(v)),
        "{at}请逐项填写筛选值"
    );
    if numeric(field(r, "operator")) {
        let value = &values[0];
        let number = value
            .as_f64()
            .or_else(|| value.as_str()?.trim().parse::<f64>().ok());
        ensure!(
            number.is_some_and(f64::is_finite),
            "{at}的第一个筛选值需要是有限数字"
        );
    }
    if let Some(map) = r.as_object_mut() {
        map.remove("values_text");
    }
    Ok(())
}

fn submitted_rows(submitted: &Value) -> Result<Vec<Value>> {
    match submitted {
        Value::Array(values) => Ok(values.clone()),
        // Retain compatibility with callers supplying serialized arrays.
        Value::String(s) => serde_json::from_str(s).map_err(|_| anyhow::anyhow!("请检查表格内容")),
        _ => anyhow::bail!("请检查表格内容"),
    }
}

pub(super) fn save_additional(
    def: &CatalogEntry,
    original: &Value,
    data: &Value,
    next: &mut Value,
) -> Result<()> {
    if !simple_filter(def, original) {
        return Ok(());
    }
    let Some(submitted) = data.get(ADDITIONAL) else {
        return Ok(());
    };
    let mut records = submitted_rows(submitted)?;
    // A sparse legacy node has no implicit catalog example. Only promote
    // the effective first condition already resolved by project_fields.
    let keys = ["field", "operator", "values", "values_text"];
    if records.is_empty()
        && (!numeric(field(next, "operator"))
            || keys.iter().all(|&k| next.get(k) == original.get(k)))
    {
        return Ok(());
    }
    let mut first = json!({});
    for key in keys {
        if let Some(value) = next.get(key) {
            first[key] = value.clone();
        }
    }
    if first["field"].is_null() && data["field"].is_string() {
        // A sparse node may omit even an explicitly selected catalog default.
        first["field"] = data["field"].clone();
    }
    read_values(&mut first).ok_or_else(|| anyhow::anyhow!("请检查首条条件的筛选值"))?;
    condition(&mut first, "首条条件")?;
    if records.is_empty() {
        return Ok(());
    }
    conditions(&mut records, &[])?;
    records.insert(0, first);
    // The resulting compound table is now the only active source. Do not
    // retain a second, stale copy of the original project checklist.
    if let Some(map) = next.as_object_mut() {
        for key in keys {
            map.remove(key);
        }
    }
    next["conditions"] = Value::Array(records);
    Ok(())
}

pub(super) fn save(
    node: &str,
    key: &str,
    original: &Value,
    data: &Value,
    next: &mut Value,
) -> Result<bool> {
    let Some(format) = Format::for_field(node, key) else {
        return Ok(false);
    };
    let name = format.key(key);
    let Some(submitted) = data.get(name) else {
        return Ok(false);
    };
    let Some(before) = format.decode(key, original) else {
        return Ok(false);
    };
    if submitted.is_string() && format == Format::Aliases {
        return Ok(false);
    }
    let mut records = submitted_rows(submitted)?;
    if records == before {
        return Ok(true);
    }
    ensure!(records.iter().all(Value::is_object), "请检查表格中的空行");
    match format {
        Format::Splits => weights(&mut records)?,
        Format::Rules => rules(&records)?,
        Format::Conditions => conditions(&mut records, &before)?,
        Format::Aliases => {
            next[key] = aliases(&records)?;
            return Ok(true);
        }
    }
    next[name] = Value::Array(records);
    if name != key
        && let Some(map) = next.as_object_mut()
    {
        // Empty structured overlays otherwise reactivate a stale text recipe.
        map.remove(key);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::super::{fields, update_config};
    use super::{ADDITIONAL, CatalogEntry, OPERATORS, additional_conditions, item, save};
    use anyhow::Result;
    use serde_json::{Value, json};

    const SPLIT: (&str, &str) = ("split_corpus", "splits_text");
    const RULE: (&str, &str) = ("overlay_dictionary_rules", "overlay_rows_text");
    const FILTER: (&str, &str) = ("filter_by_metadata", "conditions");

    fn filter() -> CatalogEntry {
        let catalog: Value =
            serde_json::from_str(include_str!("../../../../../resources/native-catalog.json"))
                .unwrap();
        let def = catalog["node_definitions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["type"] == FILTER.0)
            .unwrap();
        serde_json::from_value(def.clone()).unwrap()
    }

    #[test]
    fn new_filter_promotes_project_choices_then_reopens_as_a_single_editable_table() -> Result<()> {
        let def = filter();
        let cfg =
            json!({"field":"institution","operator":"in","values_text":"OpenAI","extension":42});
        let initial = fields::items(&def, &cfg, None);
        let extra = initial.iter().find(|f| f.key == ADDITIONAL).unwrap();
        assert_eq!(extra.value, "[]");
        assert_eq!(
            update_config(&def, &cfg, &json!({(ADDITIONAL):extra.value}))?,
            cfg
        );
        let data = json!({
            "field":"source","operator":"not_in","values":["Shanghai, China","来源，甲"],
            (ADDITIONAL):[{"field":"year","operator":"gte","values":["2020"]},
                {"field":"extra_metadata.score","operator":"lt","values":["7.5"]}]
        });
        let promoted = update_config(&def, &cfg, &data)?;
        assert_eq!(
            promoted,
            json!({"extension":42,"conditions":[
                {"field":"source","operator":"not_in","values":["Shanghai, China","来源，甲"]},
                {"field":"year","operator":"gte","values":["2020"]},
                {"field":"extra_metadata.score","operator":"lt","values":["7.5"]}
            ]})
        );
        let opened = fields::items(&def, &promoted, None);
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0].key, "conditions");
        assert!(matches!(&opened[0].kind, crate::forms::Kind::Table(_)));
        let mut edit = json!({"conditions":promoted["conditions"]});
        edit["conditions"][1]["operator"] = json!("gt");
        let next = update_config(&def, &promoted, &edit)?;
        assert_eq!(next["conditions"][1]["operator"], "gt");
        assert_eq!(next["conditions"][0], promoted["conditions"][0]);
        assert_eq!(next["extension"], 42);
        Ok(())
    }

    #[test]
    fn promotion_keeps_filter_precedence_and_never_creates_a_phantom_example() -> Result<()> {
        let def = filter();
        let mut data = json!({(ADDITIONAL):[{"field":"year","operator":"lte","values":[2026]}]});
        assert!(update_config(&def, &json!({}), &data).is_err());
        let cfg = json!({"field":"year","values":[2024,false,null,"A,B"],"values_text":"stale","conditions":[]});
        let next = update_config(&def, &cfg, &data)?;
        assert_eq!(next["conditions"][0]["values"], cfg["values"]);
        let cfg = json!({"field":"source","values_text":"一， 二, C\nD "});
        let next = update_config(&def, &cfg, &data)?;
        assert_eq!(
            next["conditions"][0]["values"],
            json!(["一", "二", "C", "D"])
        );
        let empty = json!({"field":"source","values":[],"values_text":"stale"});
        assert!(update_config(&def, &empty, &data).is_err());
        assert_eq!(
            update_config(&def, &empty, &json!({(ADDITIONAL):[]}))?,
            empty
        );
        data["field"] = json!("institution");
        data["values"] = json!(["A"]);
        let sparse = update_config(&def, &json!({}), &data)?;
        assert_eq!(sparse["conditions"][0]["field"], "institution");
        assert_eq!(sparse["conditions"][0]["values"], json!(["A"]));
        assert!(additional_conditions(&def, &sparse).is_none());
        assert!(additional_conditions(&CatalogEntry::default(), &cfg).is_none());
        Ok(())
    }

    #[test]
    fn compound_operators_match_catalog_and_numeric_comparisons_validate_only_the_first_value()
    -> Result<()> {
        let def = filter();
        let options = &def.parameter("operator").unwrap().options;
        assert_eq!(OPERATORS.len(), options.len());
        let cfg = json!({"field":"source","values":["A"]});
        for op in options {
            let name = op["value"].as_str().unwrap();
            assert!(OPERATORS.iter().any(|&(key, _)| key == name));
            let data =
                json!({(ADDITIONAL):[{"field":"year","operator":name,"values":[" -3.25e2 ","x"]}]});
            let next = update_config(&def, &cfg, &data)?;
            assert_eq!(opened(FILTER, &next)["conditions"][1]["operator"], name);
        }
        for op in ["gt", "gte", "lt", "lte"] {
            for v in [
                json!(false),
                json!(null),
                json!("NaN"),
                json!("+inf"),
                json!(" "),
                json!("1e900"),
                json!("2019年"),
            ] {
                let bad = json!({"field":"year","operator":op,"values":[v,2026]});
                assert!(update_config(&def, &cfg, &json!({(ADDITIONAL):[bad]})).is_err());
                let legacy = json!({"conditions":[{"field":"year","values":[2024]}]});
                assert!(update_config(&def, &legacy, &json!({"conditions":[bad]})).is_err());
                let first = json!({"field":"year","operator":op,"values":["x"],(ADDITIONAL):[]});
                assert!(update_config(&def, &cfg, &first).is_err());
            }
        }
        for row in [
            json!({"field":"","values":[1]}),
            json!({"field":"year","values":[]}),
            json!({"field":"year","values":["   "]}),
            json!({"field":"source","operator":"contains","values":["X",""]}),
            json!({"field":"year","operator":"bad","values":[1]}),
        ] {
            assert!(update_config(&def, &cfg, &json!({(ADDITIONAL):[row]})).is_err());
        }
        let old = json!({"conditions":[{"field":"source","operator":"eq","values":[""]}]});
        let edit = json!({"conditions":[old["conditions"][0],{"field":"year","values":[2026]}]});
        assert_eq!(update_config(&def, &old, &edit)?, edit);
        Ok(())
    }

    fn opened((node, key): (&str, &str), cfg: &Value) -> Value {
        let field = item(node, key, "参数", cfg).expect("editable table");
        let crate::forms::Kind::Table(spec) = field.kind else {
            panic!("expected table")
        };
        let mut data = json!({});
        data[&field.key] = spec.initial();
        data
    }

    fn saved((node, key): (&str, &str), cfg: &Value, data: &Value) -> Result<Value> {
        let mut changed = cfg.clone();
        assert!(save(node, key, cfg, data, &mut changed)?);
        Ok(changed)
    }

    #[test]
    fn split_defaults_legacy_text_and_structured_metadata_round_trip() -> Result<()> {
        let empty = json!({});
        let mut data = opened(SPLIT, &empty);
        assert_eq!(data["splits"][0]["ratio"], 0.7);
        assert_eq!(saved(SPLIT, &empty, &data)?, empty);
        let text = json!({"splits_text":" 训练 ： 7 \r\n\n 测试:3.00 ", "seed":10});
        data = opened(SPLIT, &text);
        assert_eq!(saved(SPLIT, &text, &data)?, text);
        data["splits"][0]["name"] = json!("训练:校准");
        data["splits"][0]["ratio"] = json!(" 2.5 ");
        let changed = saved(SPLIT, &text, &data)?;
        assert_eq!(changed["seed"], 10);
        assert!(changed.get("splits_text").is_none());
        assert_eq!(
            opened(SPLIT, &changed)["splits"][0],
            json!({"name":"训练:校准","ratio":2.5})
        );
        let cfg = json!({"splits":[{"name":"A","ratio":1,"more":{"a":[1]}}],"splits_text":"stale","extra":"保留"});
        let mut data = opened(SPLIT, &cfg);
        data["splits"][0]["ratio"] = json!("3");
        let next = saved(SPLIT, &cfg, &data)?;
        assert_eq!(next["splits"][0]["more"], cfg["splits"][0]["more"]);
        assert_eq!(next["extra"], cfg["extra"]);
        Ok(())
    }

    #[test]
    fn weights_require_finite_positive_total_and_distinct_trimmed_names() {
        let cfg = json!({});
        for invalid in [
            json!([]),
            json!([{"name":"","ratio":1}]),
            json!([{"name":"a","ratio":0}]),
            json!([{"name":"a","ratio":-1}]),
            json!([{"name":"a","ratio":"NaN"}]),
            json!([{"name":"a","ratio":"1e309"}]),
            json!([{"name":"a","ratio":1},{"name":" a ","ratio":0}]),
            json!([{"name":"a","ratio":1e308},{"name":"b","ratio":1e308}]),
        ] {
            assert!(saved(SPLIT, &cfg, &json!({"splits":invalid})).is_err());
        }
        assert!(
            saved(
                SPLIT,
                &cfg,
                &json!({"splits":[{"name":"a","ratio":1},{"name":"b","ratio":0}]})
            )
            .is_ok()
        );
    }

    #[test]
    fn rules_allow_regex_pipes_preserve_row_metadata_and_remove_stale_fallback() -> Result<()> {
        let original = json!({"overlay_rows_text":"stopwords| term ||FaLsE\nstandard_terms|GO|Go"});
        let mut edited = opened(RULE, &original);
        assert_eq!(edited["overlay_rows"][0]["enabled"], false);
        assert_eq!(edited["overlay_rows"][1]["enabled"], true);
        assert_eq!(saved(RULE, &original, &edited)?, original);
        edited["overlay_rows"][0] =
            json!({"kind":"regex_rules","source":"a|b","target":"$1|x","extra":4});
        let mut next = saved(RULE, &original, &edited)?;
        assert_eq!(opened(RULE, &next), edited);
        next["overlay_rows_text"] = json!("stopwords|stale|");
        let mut data = opened(RULE, &next);
        data["overlay_rows"][0]["enabled"] = json!(false);
        assert_eq!(saved(RULE, &next, &data)?["overlay_rows"][0]["extra"], 4);
        data["overlay_rows"][1]["target"] = json!("");
        assert!(saved(RULE, &next, &data).is_err());
        let empty = saved(RULE, &next, &json!({"overlay_rows":[]}))?;
        assert!(empty.get("overlay_rows_text").is_none());
        assert_eq!(opened(RULE, &empty), json!({"overlay_rows":[]}));
        assert_eq!(saved(RULE, &empty, &edited)?, edited);
        Ok(())
    }

    #[test]
    fn alias_text_round_trips_tabs_and_handles_literal_pipes() -> Result<()> {
        for key in [
            "country_aliases_text",
            "institution_aliases_text",
            "category_aliases_text",
        ] {
            let id = ("normalize_metadata", key);
            let cfg = json!({(key):" Org A | 学院 \r\nA|B\tB|C\n", "extra":true});
            let mut data = opened(id, &cfg);
            assert_eq!(data[key][1]["source"], "A|B");
            assert_eq!(saved(id, &cfg, &data)?, cfg);
            data[key][0]["target"] = json!("新|学院");
            let next = saved(id, &cfg, &data)?;
            assert_eq!(opened(id, &next), data);
            assert_eq!(next["extra"], true);
            for invalid in ["", "a\tb", "x\ny"] {
                data[key][0]["target"] = json!(invalid);
                assert!(saved(id, &cfg, &data).is_err());
            }
            assert_eq!(saved(id, &cfg, &json!({(key):[]}))?[key], "");
        }
        Ok(())
    }

    #[test]
    fn multiple_filter_values_keep_type_order_commas_and_unknown_fields() -> Result<()> {
        let cfg = json!({"conditions":[{"field":"year","values":[2025,false,null,"a,b"],"legacy":42},
            {"field":"source","operator":"contains","values_text":" H， X\nY "}],"field":"ignored"});
        let mut data = opened(FILTER, &cfg);
        assert_eq!(data["conditions"][1]["values"], json!(["H", "X", "Y"]));
        assert_eq!(saved(FILTER, &cfg, &data)?, cfg);
        data["conditions"][1]["values"] = json!(["X, Y", "A，B"]);
        let next = saved(FILTER, &cfg, &data)?;
        assert_eq!(next["field"], "ignored");
        assert_eq!(next["conditions"][0], cfg["conditions"][0]);
        assert!(next["conditions"][1].get("values_text").is_none());
        assert_eq!(
            opened(FILTER, &next)["conditions"][1]["values"],
            json!(["X, Y", "A，B"])
        );
        data["conditions"][0]["field"] = json!("");
        assert!(saved(FILTER, &cfg, &data).is_err());
        assert!(saved(FILTER, &cfg, &json!({"conditions":[]})).is_err());
        Ok(())
    }

    #[test]
    fn unsupported_legacy_shapes_defer_to_the_original_editor() -> Result<()> {
        for ((node, key), cfg) in [
            (SPLIT, json!({"splits_text":"broken"})),
            (
                RULE,
                json!({"overlay_rows":[{"kind":"external","source":"x"}]}),
            ),
            (RULE, json!({"overlay_rows_text":"stopwords|a||yes"})),
            (
                FILTER,
                json!({"conditions":[{"field":"a","values":[["x"]]}]}),
            ),
            (
                FILTER,
                json!({"conditions":[{"field":"a","values":["a\nb"]}]}),
            ),
            (
                ("normalize_metadata", "country_aliases_text"),
                json!({"country_aliases_text":"first|second|unknown"}),
            ),
        ] {
            assert!(item(node, key, "参数", &cfg).is_none());
            let mut next = cfg.clone();
            assert!(!save(node, key, &cfg, &cfg, &mut next)?);
            assert_eq!(next, cfg);
        }
        Ok(())
    }
}
