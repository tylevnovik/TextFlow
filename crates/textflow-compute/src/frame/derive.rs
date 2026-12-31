use super::*;

pub(super) fn projection_names(entry: &str) -> (&str, &str) {
    entry
        .split_once('=')
        .map_or((entry, entry), |(l, r)| (l.trim(), r.trim()))
}

pub(super) fn project(input: &Frame, cfg: &Value, control: &RunControl) -> Result<Frame> {
    let selected = list(cfg, "columns");
    let mut columns = vec![];
    let mut source = vec![];
    if selected.is_empty() {
        return input.project(0..input.rows.len(), control);
    }
    for entry in &selected {
        let (from, to) = projection_names(entry);
        input.require(from)?;
        fresh(&mut columns, to)?;
        source.push(from);
    }
    let mut out = empty(columns);
    for (i, row) in input.rows.iter().enumerate() {
        check_step(control, i)?;
        let row = source
            .iter()
            .zip(&out.columns)
            .map(|(s, t)| (t.clone(), row[*s].clone()))
            .collect();
        out.push(Value::Object(row), vec![Origin(0, i)])?;
    }
    Ok(out)
}

fn cast(v: &Value, ty: &str) -> Result<Value> {
    match ty {
        "text" => Ok(Value::String(scalar(v)?)),
        "number" => finite(number(v).context("需要有限数值")?),
        "integer" => {
            if v.is_i64() || v.is_u64() {
                return Ok(v.clone());
            }
            let raw = scalar(v)?;
            if let Ok(x) = raw.trim().parse::<i64>() {
                return Ok(x.into());
            }
            if let Ok(x) = raw.trim().parse::<u64>() {
                return Ok(x.into());
            }
            let x = number(v).context("需要整数")?;
            ensure!(
                x.fract() == 0. && x.abs() <= 9_007_199_254_740_991.,
                "需要能精确表示的整数"
            );
            Ok((x as i64).into())
        }
        "boolean" => match scalar(v)?.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "是" => Ok(true.into()),
            "false" | "0" | "否" => Ok(false.into()),
            _ => bail!("布尔值限于 true / false、是 / 否、1 / 0"),
        },
        "year" => {
            let s = scalar(v)?;
            let s = s.trim();
            let year = s
                .get(..4)
                .filter(|prefix| prefix.bytes().all(|v| v.is_ascii_digit()))
                .context("需要四位年份或以四位年份开头的日期")?
                .parse::<u32>()?;
            ensure!(
                year > 0 && (s.len() == 4 || s[4..].starts_with(['-', '/', '年', '.'])),
                "年份格式不正确"
            );
            Ok(year.into())
        }
        _ => bail!("未知数据类型「{ty}」"),
    }
}

fn operation(a: &Value, b: &Value, op: &str, separator: &str) -> Result<Value> {
    if missing(a) {
        return Ok(Value::Null);
    }
    match op {
        "length" => return Ok(scalar(a)?.chars().count().into()),
        "trim" => return Ok(scalar(a)?.trim().into()),
        "lowercase" => return Ok(scalar(a)?.to_lowercase().into()),
        "concat" => {
            let mut value = scalar(a)?;
            if !missing(b) {
                value.push_str(separator);
                value.push_str(&scalar(b)?);
            }
            return Ok(value.into());
        }
        "ln" => {
            let x = number(a).context("对数输入需要数值")?;
            ensure!(x > 0., "对数输入必须大于零");
            return finite(x.ln());
        }
        _ => (),
    }
    if missing(b) {
        return Ok(Value::Null);
    }
    let a = number(a).context("左列需要数值")?;
    let b = number(b).context("右列或常数需要数值")?;
    match op {
        "add" => finite(a + b),
        "subtract" => finite(a - b),
        "multiply" => finite(a * b),
        "divide" | "percentage" if b == 0. => Ok(Value::Null),
        "divide" => finite(a / b),
        "percentage" => finite(a / b * 100.),
        _ => bail!("未知计算方式「{op}」"),
    }
}

pub(super) fn calculate(
    kind: Step,
    input: &Frame,
    cfg: &Value,
    control: &RunControl,
) -> Result<Frame> {
    let field = text(cfg, "field");
    let other = text(cfg, "other_field");
    let mut name = text(cfg, "new_field");
    let mut columns = input.columns.clone();
    let op = text(cfg, "calculation");
    let separator = cfg["concat_separator"].as_str().unwrap_or_default();
    if kind == Step::DeriveColumn && op == "concat" {
        ensure!(
            separator.chars().count() <= 32 && !separator.chars().any(char::is_control),
            "拼接分隔符最多 32 个字符，不能包含控制符"
        );
    }
    let ty = text(cfg, "data_type");
    let missing_mode = text(cfg, "missing_mode");
    input.require(field)?;
    let mut replacement = Value::Null;
    match kind {
        Step::DeriveColumn => {
            fresh(&mut columns, name)?;
            ensure!(
                matches!(
                    op,
                    "add"
                        | "subtract"
                        | "multiply"
                        | "divide"
                        | "percentage"
                        | "concat"
                        | "trim"
                        | "lowercase"
                        | "ln"
                        | "length"
                ),
                "请选择计算方式"
            );
            if !matches!(op, "trim" | "lowercase" | "ln" | "length") {
                if !other.is_empty() {
                    input.require(other)?;
                } else {
                    ensure!(!missing(&cfg["constant"]), "请指定右列或常数");
                }
            }
        }
        Step::ConvertColumn => {
            ensure!(
                matches!(ty, "text" | "integer" | "number" | "boolean" | "year"),
                "请选择转换类型"
            );
            if name.is_empty() {
                name = field;
            } else if name != field {
                fresh(&mut columns, name)?;
            }
        }
        Step::FillMissing => {
            name = field;
            replacement = match missing_mode {
                "drop" | "flag" | "error" => Value::Null,
                "fill" => cast(&cfg["replacement"], ty)?,
                "mean" | "median" => {
                    let mut v = input
                        .rows
                        .iter()
                        .filter(|r| !missing(&r[field]))
                        .map(|r| number(&r[field]).context("计算填补值时发现非数值"))
                        .collect::<Result<Vec<_>>>()?;
                    ensure!(!v.is_empty(), "没有可用于填补的有效数值");
                    if missing_mode == "mean" {
                        finite(v.iter().sum::<f64>() / v.len() as f64)?
                    } else {
                        v.sort_by(f64::total_cmp);
                        finite(v[(v.len() - 1) / 2] / 2. + v[v.len() / 2] / 2.)?
                    }
                }
                _ => bail!("请选择缺失值处理方式"),
            };
            if missing_mode == "flag" {
                name = text(cfg, "new_field");
                fresh(&mut columns, name)?;
            }
        }
        _ => bail!("不支持的列操作"),
    }
    let mut out = empty(columns);
    let (mut absent, mut invalid, mut undefined) = (0, 0, 0);
    for (i, r) in input.rows.iter().enumerate() {
        check_step(control, i)?;
        let a = &r[field];
        absent += usize::from(missing(a));
        let result = match kind {
            Step::FillMissing => match missing_mode {
                "flag" => Ok(missing(a).into()),
                _ if !missing(a) => Ok(a.clone()),
                "drop" => continue,
                "error" => bail!("第 {} 行「{field}」缺值", i + 1),
                _ => Ok(replacement.clone()),
            },
            Step::ConvertColumn => {
                if missing(a) {
                    Ok(Value::Null)
                } else {
                    cast(a, ty)
                }
            }
            _ => {
                let b = if other.is_empty() {
                    &cfg["constant"]
                } else {
                    &r[other]
                };
                undefined +=
                    usize::from(matches!(op, "divide" | "percentage") && number(b) == Some(0.));
                operation(a, b, op, separator)
            }
        };
        let value = match result {
            Ok(x) => x,
            Err(_) if cfg["invalid"] == "null" => {
                invalid += 1;
                Value::Null
            }
            Err(e) => return Err(e.context(format!("第 {} 行「{field}」", i + 1))),
        };
        let mut row = r.clone();
        row[name] = value;
        out.push(row, vec![Origin(0, i)])?;
    }
    out.audit = json!({"missing_count":absent,"excluded_count":input.rows.len()-out.rows.len(),
        "invalid_count":invalid,"zero_divisors":undefined,"replacement":replacement,"output_field":name});
    Ok(out)
}
