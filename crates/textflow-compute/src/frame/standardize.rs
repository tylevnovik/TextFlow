//! Per-column scaling, preserving input order and each group's denominator.
//! Correlation and scaling use the same centering and compensated sums.
use super::*;
use indexmap::IndexMap;
pub(super) struct Center {
    factor: f64,
    peak: f64,
    mean: f64,
}
pub(super) fn sum(xs: impl Iterator<Item = f64>) -> f64 {
    let mut total: f64 = 0.;
    let mut residue = 0.;
    for x in xs {
        let t = total + x;
        residue += if total.abs() >= x.abs() {
            (total - t) + x
        } else {
            (x - t) + total
        };
        total = t;
    }
    total + residue
}

/// Translation before scaling protects small differences on a large offset.
/// Fall back to half-scale subtraction when opposite finite signs overflow.
pub(super) fn center(data: &mut [f64]) -> Option<Center> {
    let origin = data[0];
    let factor = if data.iter().all(|x| (*x - origin).is_finite()) {
        1.
    } else {
        0.5
    };
    let mut peak: f64 = 0.;
    for v in &mut *data {
        *v = *v * factor - origin * factor;
        peak = peak.max(v.abs());
    }
    if peak == 0. {
        return None;
    }
    let mean = sum(data.iter().map(|v| v / peak)) / data.len() as f64;
    for v in data {
        *v = *v / peak - mean;
    }
    Some(Center {
        factor,
        peak,
        mean: mean.mul_add(peak, origin * factor) / factor,
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Debug)]
#[serde(rename_all = "snake_case")]
pub(super) enum Method {
    Population,
    Sample,
    Minmax,
    Share,
}
impl Method {
    pub(super) fn metric(self) -> textflow_files::metrics::Metric {
        use textflow_files::metrics::Metric;
        match self {
            Self::Population => Metric::PopulationScore,
            Self::Sample => Metric::SampleScore,
            Self::Minmax => Metric::ScaledRange,
            Self::Share => Metric::ScaledShare,
        }
    }
    pub(super) fn unit_interval(self) -> bool {
        matches!(self, Self::Minmax | Self::Share)
    }
}

#[derive(Clone, Copy)]
struct Summary {
    valid: usize,
    offset: Option<f64>,
    divisor: Option<f64>,
    reason: &'static str,
}
impl Summary {
    /// On success, values now contain the transformed numbers. On failure
    /// to define a denominator no transformed number will be published.
    fn compute(method: Method, values: &mut [f64]) -> Result<Self> {
        let n = values.len();
        let mut out = Self {
            valid: n,
            offset: None,
            divisor: None,
            reason: "已计算",
        };
        if values.is_empty() {
            out.reason = "没有有效观测";
            return Ok(out);
        }
        let first = values[0];
        let (offset, divisor) = match method {
            Method::Population | Method::Sample => {
                if n == 1 && method == Method::Sample {
                    out.offset = Some(first);
                    out.reason = "样本不足";
                    return Ok(out);
                }
                let Some(c) = center(values) else {
                    out.offset = Some(first);
                    out.divisor = Some(0.);
                    out.reason = "组内为常量";
                    return Ok(out);
                };
                let df = n - usize::from(method == Method::Sample);
                let sd = (sum(values.iter().map(|v| v * v)) / df as f64).sqrt();
                for value in values {
                    *value /= sd;
                }
                (c.mean, sd * c.peak / c.factor)
            }
            Method::Minmax => {
                let lo = values.iter().copied().fold(first, f64::min);
                let hi = values.iter().copied().fold(first, f64::max);
                if lo == hi {
                    out.reason = "组内为常量";
                } else {
                    for value in values {
                        *value = (*value - lo) / (hi - lo);
                    }
                }
                (lo, hi - lo)
            }
            Method::Share => {
                let total = sum(values.iter().copied());
                if total == 0. {
                    out.reason = "组内合计为零";
                } else {
                    for value in values {
                        *value /= total;
                    }
                }
                (0., total)
            }
        };
        ensure!(
            offset.is_finite() && divisor.is_finite() && (divisor > 0. || out.reason != "已计算"),
            "基准值或除数超出可表示的数值范围，请先换算单位"
        );
        out.offset = Some(offset);
        out.divisor = Some(divisor);
        Ok(out)
    }
}

pub(super) fn run(input: &Frame, cfg: &Value, control: &RunControl) -> Result<Frame> {
    let field = text(cfg, "value_field");
    input.require(field)?;
    let by = list(cfg, "group_by");
    names(input, &by)?;
    ensure!(
        !by.iter().any(|key| key == field),
        "度量列不能同时作为分组列"
    );
    let method: Method = serde_json::from_value(cfg["scale_method"].clone())
        .context("请选择总体或样本标准分、极差归一或组内占比")?;
    let keep = match text(cfg, "scale_missing") {
        "keep" => true,
        "error" => false,
        _ => bail!("请选择缺失值处理方式"),
    };
    let name = text(cfg, "new_field");
    let n = format!("{name}_n");
    let offset = format!("{name}_offset");
    let divisor = format!("{name}_divisor");
    let status = format!("{name}_status");
    let algorithm = format!("{name}_method");
    let mut columns = input.columns.clone();
    for f in [name, &n, &offset, &divisor, &status, &algorithm] {
        fresh(&mut columns, f)?;
    }
    capacity(input.rows.len(), columns.len())?;
    let mut groups = IndexMap::<Vec<&Value>, Vec<usize>>::new();
    let mut data = Vec::with_capacity(input.rows.len());
    let mut slots = Vec::with_capacity(input.rows.len());
    let mut absent = 0;
    for (i, row) in input.rows.iter().enumerate() {
        check_step(control, i)?;
        for col in &by {
            ensure!(
                !missing(&row[col]) && !row[col].is_array() && !row[col].is_object(),
                "第 {} 行的分组列「{col}」缺失或含有复合值，请先处理",
                i + 1
            );
        }
        let group = groups.entry(key(row, &by));
        slots.push(group.index());
        let ids = group.or_default();
        let v = &row[field];
        if missing(v) {
            ensure!(
                keep,
                "第 {} 行的「{field}」缺值，请先填补或选择保留空值",
                i + 1
            );
            absent += 1;
            data.push(None);
        } else {
            let x =
                number(v).with_context(|| format!("第 {} 行的「{field}」不是有限数值", i + 1))?;
            ensure!(
                method != Method::Share || x >= 0.,
                "第 {} 行有负值，不能计算组内占比",
                i + 1
            );
            ids.push(i);
            data.push(Some(x));
        }
    }
    let mut summaries = Vec::with_capacity(groups.len());
    let mut buf = vec![];
    let mut undefined = 0;
    for (i, ids) in groups.into_values().enumerate() {
        check_step(control, i)?;
        buf.clear();
        buf.extend(ids.iter().map(|j| data[*j].expect("valid number")));
        let stats = Summary::compute(method, &mut buf)
            .with_context(|| format!("第 {} 组无法换算", i + 1))?;
        let ok = stats.reason == "已计算";
        if !ok {
            undefined += ids.len();
        }
        for (&j, &value) in ids.iter().zip(&buf) {
            if ok {
                data[j] = Some(value);
            }
        }
        summaries.push(stats);
    }
    let mut out = empty(columns);
    for (i, source) in input.rows.iter().enumerate() {
        check_step(control, i)?;
        let stats = summaries[slots[i]];
        let mut row = source.clone();
        let reason = if data[i].is_none() && stats.valid > 0 {
            "缺少数值"
        } else {
            stats.reason
        };
        row[name] = if reason == "已计算" {
            finite(data[i].unwrap())?
        } else {
            Value::Null
        };
        row[&n] = stats.valid.into();
        row[&offset] = json!(stats.offset);
        row[&divisor] = json!(stats.divisor);
        row[&status] = reason.into();
        row[&algorithm] = json!(method);
        out.push(row, vec![Origin(0, i)])?;
    }
    out.audit = json!({"scale_method":method,"group_by":by,"value_field":field,"new_field":name,
        "group_count":summaries.len(),"missing_count":absent,"undefined_count":undefined,
        "undefined_groups":summaries.iter().filter(|s|s.reason!="已计算").count(),
        "source_scope":"row","denominator_scope":"group"});
    Ok(out)
}

/// Expand selected observations into the union of their actual denominator
/// rows. This uses the archived, order-preserving output and original audit,
/// so storage remains linear even for one large group.
pub fn scale_contributors(
    rows: &[Value],
    audit: &Value,
    ids: &BTreeSet<usize>,
    control: &RunControl,
) -> Result<BTreeSet<usize>> {
    let by = serde_json::from_value::<Vec<String>>(audit["group_by"].clone())
        .context("无法核对原运行的分组列")?;
    let value = text(audit, "value_field");
    let name = text(audit, "new_field");
    let n = format!("{name}_n");
    let method = format!("{name}_method");
    ensure!(
        audit["denominator_scope"] == "group" && !value.is_empty() && !name.is_empty(),
        "原运行未保留标准化依据"
    );
    let mut groups = HashMap::new();
    for &i in ids {
        let row = rows.get(i).context("选中行不在标准化表内")?;
        let count = row[&n].as_u64().context("未找到原分母计数")?;
        ensure!(
            by.iter().all(|s| !missing(&row[s])),
            "无法核对原运行的分组键"
        );
        groups.entry(key(row, &by)).or_insert((count, 0u64));
    }
    let mut out = BTreeSet::new();
    for (i, row) in rows.iter().enumerate() {
        check_step(control, i)?;
        if let Some((expected, found)) = groups.get_mut(&key(row, &by)) {
            ensure!(
                row[&n] == *expected && row[&method] == audit["scale_method"],
                "组内记录与原标准化口径不符"
            );
            if !missing(&row[value]) {
                ensure!(number(&row[value]).is_some(), "分母包含无法核对的数值");
                out.insert(i);
                *found += 1;
            }
        }
    }
    ensure!(
        groups.values().all(|(expected, found)| expected == found),
        "有效行数与原运行不符，无法确认分母"
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn apply(rows: Value, method: &str) -> Result<Frame> {
        let input = Frame::from_rows(rows.as_array().unwrap().clone())?;
        let cfg = json!({"group_by":"g","value_field":"v","new_field":"u",
                       "scale_method":method,"scale_missing":"keep"});
        transform(
            "standardize_values",
            &cfg,
            &input,
            None,
            &RunControl::default(),
        )
    }
    #[test]
    fn group_counts_are_not_zero_imputation() -> Result<()> {
        let rows = json!([{"g":"a","v":"1"},{"g":"b","v":null},{"g":"a","v":""},
            {"g":"c","v":0},{"g":"a","v":3},{"g":"d","v":"0"},{"g":"d","v":0}]);
        let out = apply(rows.clone(), "population")?;
        assert_eq!(out.rows[0]["u"], -1.);
        assert_eq!(out.rows[4]["u"], 1.);
        assert_eq!(out.rows[0]["u_offset"], 2.);
        assert_eq!(out.rows[0]["u_divisor"], 1.);
        assert_eq!(out.rows[2]["u_n"], 2);
        assert_eq!(out.rows[2]["u_status"], "缺少数值");
        assert_eq!(out.rows[1]["u_status"], "没有有效观测");
        assert_eq!(out.rows[1]["u_n"], 0);
        assert_eq!(out.rows[5]["u_status"], "组内为常量");
        assert!(out.rows[3]["u"].is_null());
        assert_eq!(out.audit["group_count"], 4);
        assert_eq!(out.audit["missing_count"], 2);
        assert_eq!(out.audit["undefined_count"], 3);
        let query = |ids| scale_contributors(&out.rows, &out.audit, &ids, &RunControl::default());
        assert_eq!(query(BTreeSet::from([0, 2, 4]))?, BTreeSet::from([0, 4]));
        assert_eq!(query(BTreeSet::from([1]))?, BTreeSet::new());
        let mut stale = out.rows.clone();
        stale[4]["v"] = Value::Null;
        assert!(
            scale_contributors(
                &stale,
                &out.audit,
                &BTreeSet::from([0]),
                &RunControl::default()
            )
            .is_err()
        );
        for (i, source) in out.origins.iter().enumerate() {
            assert_eq!(source, &[Origin(0, i)]);
        }
        let out = apply(rows.clone(), "sample")?;
        assert!(
            (out.rows[0]["u"].as_f64().unwrap() + std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-14
        );
        assert_eq!(out.rows[3]["u_status"], "样本不足");
        assert!(out.rows[3]["u_divisor"].is_null());
        let out = apply(rows.clone(), "share")?;
        assert_eq!(out.rows[0]["u"], 0.25);
        assert_eq!(out.rows[3]["u_status"], "组内合计为零");
        let out = apply(rows, "minmax")?;
        assert_eq!(out.rows[0]["u"], 0.);
        assert_eq!(out.rows[4]["u"], 1.);
        Ok(())
    }
    #[test]
    fn preserve_small_spreads_and_opposite_signs() -> Result<()> {
        let rows = json!([{"g":1,"v":1e16},{"g":1,"v":1e16+2.0},
                       {"g":"1","v":-1e308},{"g":"1","v":1e308}]);
        let out = apply(rows, "population")?;
        assert_eq!(out.rows[0]["u"], -1.);
        assert_eq!(out.rows[1]["u"], 1.);
        assert_eq!(out.rows[2]["u"], -1.);
        assert_eq!(out.rows[3]["u_divisor"], 1e308);
        Ok(())
    }
    #[test]
    fn refuse_ambiguous_or_unrepresentable_results() -> Result<()> {
        for rows in [
            json!([{"g":null,"v":1}]),
            json!([{"g":"X","v":-1}]),
            json!([{"g":1,"v":"NaN"}]),
            json!([{"g":1,"v":0,"u_n":2}]),
            json!([{"g":0,"v":1e308},{"g":0,"v":1e308}]),
        ] {
            assert!(apply(rows, "share").is_err());
        }
        let mut input = Frame::from_rows(vec![json!({"a":null})])?;
        let mut cfg = json!({"value_field":"a","new_field":"u","scale_missing":"error","scale_method":"minmax"});
        let exec = |input: &Frame, cfg: &Value| run(input, cfg, &RunControl::default());
        assert!(exec(&input, &cfg).is_err());
        input.rows.clear();
        let out = exec(&input, &cfg)?;
        assert!(out.rows.is_empty());
        assert_eq!(out.columns.len(), 7);
        cfg["scale_method"] = "ask".into();
        assert!(exec(&input, &cfg).is_err());
        Ok(())
    }
}
