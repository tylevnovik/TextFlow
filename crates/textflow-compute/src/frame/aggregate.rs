use super::*;
use indexmap::IndexMap;

pub(super) const TERM_FIELDS: &[&str] = &["term", "source_count"];

pub(super) fn unique(
    input: &Frame,
    cfg: &Value,
    terms: bool,
    control: &RunControl,
) -> Result<Frame> {
    let fields = if terms {
        vec![text(cfg, "field").to_owned()]
    } else {
        list(cfg, "keys")
    };
    ensure!(!fields.is_empty(), "请指定去重键");
    names(input, &fields)?;
    let mut groups = IndexMap::<Vec<Value>, Vec<usize>>::new();
    let mut absent = 0;
    for (i, r) in input.rows.iter().enumerate() {
        check_step(control, i)?;
        let k = if terms {
            if missing(&r[&fields[0]]) {
                absent += 1;
                continue;
            }
            let mut name = scalar(&r[&fields[0]])?.trim().to_string();
            if cfg["case_sensitive"] == false {
                name = name.to_lowercase();
            }
            vec![Value::String(name)]
        } else {
            fields.iter().map(|f| r[f].clone()).collect()
        };
        groups.entry(k).or_default().push(i);
    }
    let mut out = empty(if terms {
        TERM_FIELDS.iter().map(|s| s.to_string()).collect()
    } else {
        input.columns.clone()
    });
    for (k, ids) in groups {
        let row = if terms {
            json!({"term":k[0],"source_count":ids.len()})
        } else {
            let index = match text(cfg, "keep") {
                "first" => ids[0],
                "last" => ids[ids.len() - 1],
                "reject" if ids.len() == 1 => ids[0],
                "reject" => bail!("第 {}、{} 行去重键重复", ids[0] + 1, ids[1] + 1),
                _ => bail!("未知去重规则"),
            };
            input.rows[index].clone()
        };
        out.push(row, ids.into_iter().map(|i| Origin(0, i)).collect())?;
    }
    out.audit =
        json!({"missing_count":absent,"merged_count":input.rows.len()-absent-out.rows.len()});
    Ok(out)
}

fn reduce(input: &Frame, ids: &[usize], metric: &str, method: &str) -> Result<Value> {
    if method == "count" {
        return Ok(ids.len().into());
    }
    let present = ids
        .iter()
        .map(|&i| &input.rows[i][metric])
        .filter(|v| !missing(v));
    if method == "distinct" {
        return Ok(present.collect::<HashSet<_>>().len().into());
    }
    if method == "nonempty" {
        return Ok(present.count().into());
    }
    if method == "unique" {
        ensure!(
            ids.len() == 1,
            "同一单元格对应多条记录，请选择明确的汇总方法"
        );
        return Ok(input.rows[ids[0]][metric].clone());
    }
    let mut values = present
        .map(|v| number(v).with_context(|| format!("「{metric}」含非数值，不能按此方法汇总")))
        .collect::<Result<Vec<_>>>()?;
    if values.is_empty() {
        return Ok(Value::Null);
    }
    let n = values.len();
    let sum = values.iter().sum::<f64>();
    match method {
        "sum" => finite(sum),
        "mean" => finite(sum / n as f64),
        "median" => {
            values.sort_by(f64::total_cmp);
            finite(values[(n - 1) / 2] / 2. + values[n / 2] / 2.)
        }
        "min" => finite(values.iter().copied().fold(f64::INFINITY, f64::min)),
        "max" => finite(values.iter().copied().fold(f64::NEG_INFINITY, f64::max)),
        "stddev" if n < 2 => Ok(Value::Null),
        "stddev" => {
            let mean = sum / n as f64;
            finite((values.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1) as f64).sqrt())
        }
        _ => bail!("未知汇总方式「{method}」"),
    }
}

pub(super) fn group(
    input: &Frame,
    cfg: &Value,
    pivot: bool,
    control: &RunControl,
) -> Result<Frame> {
    let fields = list(cfg, "group_by");
    names(input, &fields)?;
    let axis = text(cfg, "pivot_field");
    let metric = text(cfg, "value_field");
    let method = text(cfg, "aggregation");
    let name = text(cfg, "new_field");
    ensure!(
        matches!(
            method,
            "count"
                | "nonempty"
                | "distinct"
                | "unique"
                | "sum"
                | "max"
                | "min"
                | "mean"
                | "median"
                | "stddev"
        ),
        "未知汇总方式"
    );
    if method != "count" {
        input.require(metric)?;
    }
    let mut columns = fields.clone();
    if pivot {
        input.require(axis)?;
        ensure!(
            !fields.iter().any(|k| k == axis),
            "透视列不能同时用作分组列"
        );
    } else {
        fresh(&mut columns, name)?;
    }
    let mut labels = BTreeSet::new();
    let mut axes = HashMap::new();
    let mut groups = IndexMap::<Vec<&Value>, IndexMap<String, Vec<usize>>>::new();
    let mut absent = 0;
    for (i, r) in input.rows.iter().enumerate() {
        check_step(control, i)?;
        absent += usize::from(method != "count" && missing(&r[metric]));
        let label = if pivot {
            ensure!(
                !missing(&r[axis]),
                "第 {} 行透视列缺失，请先处理缺失值",
                i + 1
            );
            let label = scalar(&r[axis])?;
            if let Some(old) = axes.insert(label.clone(), &r[axis]) {
                ensure!(old == &r[axis], "透视值转为文本后同名，请先显式转换列类型");
            }
            labels.insert(label.clone());
            ensure!(
                labels.len() + fields.len() <= MAX_COLUMNS,
                "透视后超过 256 列，请先筛选"
            );
            label
        } else {
            name.to_owned()
        };
        groups
            .entry(key(r, &fields))
            .or_default()
            .entry(label)
            .or_default()
            .push(i);
    }
    for label in &labels {
        fresh(&mut columns, label)?;
    }
    capacity(groups.len(), columns.len())?;
    let mut out = empty(columns);
    for (group, buckets) in groups {
        check_step(control, out.rows.len())?;
        let mut row: Map<_, _> = fields
            .iter()
            .cloned()
            .zip(group.into_iter().cloned())
            .collect();
        let mut origins = vec![];
        for label in &labels {
            row.insert(label.clone(), Value::Null);
        }
        for (label, ids) in buckets {
            let value = reduce(input, &ids, metric, method)?;
            row.insert(label, value);
            origins.extend(ids.into_iter().map(|i| Origin(0, i)));
        }
        origins.sort_unstable_by_key(|v| v.1);
        out.push(Value::Object(row), origins)?;
    }
    let used_metric = if method == "count" { "" } else { metric };
    out.audit = json!({"aggregation":method,"missing_count":absent,"group_by":fields,
        "merged_count":input.rows.len().saturating_sub(out.rows.len()),"value_field":used_metric,"pivot_columns":labels.len()});
    Ok(out)
}
pub(super) fn unpivot(input: &Frame, cfg: &Value, control: &RunControl) -> Result<Frame> {
    let fields = list(cfg, "columns");
    names(input, &fields)?;
    ensure!(!fields.is_empty(), "请选择展开的数值列");
    let keys = input
        .columns
        .iter()
        .filter(|k| !fields.contains(k))
        .cloned()
        .collect::<Vec<_>>();
    let header = text(cfg, "name_field");
    let value = text(cfg, "value_field");
    let mut columns = keys.clone();
    fresh(&mut columns, header)?;
    fresh(&mut columns, value)?;
    capacity(input.rows.len().saturating_mul(fields.len()), columns.len())?;
    let mut out = empty(columns);
    let mut skipped = 0;
    for (i, r) in input.rows.iter().enumerate() {
        check_step(control, i)?;
        let base = cols(r, &keys);
        for name in &fields {
            if cfg["drop_missing"] == true && missing(&r[name]) {
                skipped += 1;
                continue;
            }
            let mut next = base.clone();
            next.insert(header.into(), name.clone().into());
            next.insert(value.into(), r[name].clone());
            out.push(Value::Object(next), vec![Origin(0, i)])?;
        }
    }
    out.audit = json!({"excluded_count":skipped,"expanded":fields});
    Ok(out)
}
