//! Paired observations are the evidence. Never substitute a missing cell
//! with a zero or report a constant variable as uncorrelated.
use super::Operation;
use crate::{
    RunControl,
    frame::{Frame, MAX_CELLS, Origin, check_step, list, missing, names, number, text},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

pub(super) const COLUMNS: &[&str] = &[
    "row_variable",
    "column_variable",
    "coefficient",
    "paired_n",
    "excluded_n",
    "total_n",
    "pair_status",
    "correlation_method",
    "pair_missing",
    "minimum_pairs",
];

pub(super) fn check(c: &Value, t: &Frame) -> Result<()> {
    let cols = list(c, "numeric_columns");
    ensure!(
        (2..=20).contains(&cols.len()),
        "请为相关分析选择 2 至 20 个不同的数值列"
    );
    names(t, &cols)?;
    ensure!(
        matches!(text(c, "correlation_method"), "pearson" | "spearman"),
        "请选择 Pearson 或 Spearman"
    );
    ensure!(
        matches!(text(c, "pair_missing"), "reject" | "pairwise" | "listwise"),
        "请选择成对缺失值的处理方式"
    );
    ensure!(
        c["minimum_pairs"]
            .as_u64()
            .is_some_and(|n| (2..=100_000).contains(&n)),
        "每对至少需要 2 至 100000 条有效记录"
    );
    Ok(())
}

fn midranks(data: &mut [f64]) {
    let mut ids = (0..data.len()).collect::<Vec<_>>();
    ids.sort_unstable_by(|&i, &j| data[i].total_cmp(&data[j]));
    let mut i = 0;
    while i < ids.len() {
        let mut j = i + 1;
        while j < ids.len() && data[ids[i]] == data[ids[j]] {
            j += 1;
        }
        let rank = (i + 1 + j) as f64 / 2.;
        for &k in &ids[i..j] {
            data[k] = rank;
        }
        i = j;
    }
}

fn sum(xs: impl Iterator<Item = f64>) -> f64 {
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
fn center(data: &mut [f64]) -> bool {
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
        return false;
    }
    let mean = sum(data.iter().map(|v| v / peak)) / data.len() as f64;
    for v in data {
        *v = *v / peak - mean;
    }
    true
}

fn coefficient(
    a: &mut [f64],
    b: &mut [f64],
    ranked: bool,
    min: usize,
) -> (Option<f64>, &'static str) {
    if a.len() < min {
        return (None, "配对不足");
    }
    if ranked {
        midranks(a);
        midranks(b);
    }
    if !center(a) || !center(b) {
        return (None, "变量为常数");
    }
    let denominator = (sum(a.iter().map(|x| x * x)) * sum(b.iter().map(|x| x * x))).sqrt();
    let r = sum(a.iter().zip(&*b).map(|(x, y)| x * y)) / denominator;
    (Some(r.clamp(-1., 1.)), "已计算")
}

pub(super) fn run(op: &Operation, c: &Value, t: &Frame, control: &RunControl) -> Result<Frame> {
    let fields = list(c, "numeric_columns");
    let method = text(c, "correlation_method");
    let policy = text(c, "pair_missing");
    let min = c["minimum_pairs"].as_u64().context("请填写最低配对数")? as usize;
    let n = t.rows.len();
    let mut complete = vec![true; n];
    let mut absent = vec![0usize; fields.len()];
    let mut columns = vec![Vec::with_capacity(n); fields.len()];
    for (i, row) in t.rows.iter().enumerate() {
        check_step(control, i)?;
        for (j, field) in fields.iter().enumerate() {
            let value = &row[field];
            if missing(value) {
                ensure!(
                    policy != "reject",
                    "第 {} 行「{field}」缺值。请先填补，或选择逐对、整行排除。",
                    i + 1
                );
                complete[i] = false;
                absent[j] += 1;
                columns[j].push(None);
            } else {
                columns[j].push(Some(number(value).with_context(|| {
                    format!(
                        "第 {} 行「{field}」不是有限数值。请先转换列类型，无法解析的值不能当缺值。",
                        i + 1
                    )
                })?));
            }
        }
    }
    let mut out = Frame::new(op.labels(), vec![])?;
    let mut links = 0;
    let mut undefined = 0;
    let mut cells = vec![None; fields.len() * fields.len()];
    let mut min_pairs = n;
    let mut max_pairs = 0;
    for i in 0..fields.len() {
        for j in i..fields.len() {
            control.check()?;
            let mut a = vec![];
            let mut b = vec![];
            let mut origins = vec![];
            for (k, (&x, &y)) in columns[i].iter().zip(&columns[j]).enumerate() {
                check_step(control, k)?;
                if let (Some(x), Some(y)) = (x, y)
                    && (policy != "listwise" || complete[k])
                {
                    origins.push(Origin(0, k));
                    a.push(x);
                    b.push(y);
                }
            }
            let pairs = origins.len();
            let copies = if i == j { 1 } else { 2 };
            links += pairs * copies;
            ensure!(
                links <= MAX_CELLS,
                "成对来源超过 400 万条。请减少变量数或先筛选记录，保留可追溯的样本范围。"
            );
            min_pairs = min_pairs.min(pairs);
            max_pairs = max_pairs.max(pairs);
            let (r, status) = coefficient(&mut a, &mut b, method == "spearman", min);
            if r.is_none() {
                undefined += copies;
            }
            let mut cell = |row: usize, col: usize, evidence: Vec<Origin>| {
                let data = json!({"row_variable":fields[row],"column_variable":fields[col],"coefficient":r,
                    "paired_n":pairs,"excluded_n":n-pairs,"total_n":n,"pair_status":status,
                    "correlation_method":method,"pair_missing":policy,"minimum_pairs":min});
                cells[row * fields.len() + col] = Some((data, evidence));
            };
            if i != j {
                cell(j, i, origins.clone())
            }
            cell(i, j, origins);
        }
    }
    for cell in cells {
        let (row, evidence) = cell.context("配对矩阵缺少结果")?;
        out.push(row, evidence)?;
    }
    out.audit = json!({"fields":fields,"correlation_method":method,"pair_missing":policy,"minimum_pairs":min,
        "source_rows":n,"incomplete_rows":complete.iter().filter(|v|!**v).count(),"absent_by_column":absent,
        "unavailable_cells":undefined,"min_paired_n":min_pairs,"max_paired_n":max_pairs,
        "excluded_count":if policy=="listwise"{Some(complete.iter().filter(|v|!**v).count())}else{None}});
    Ok(out)
}

#[cfg(test)]
mod tests;
