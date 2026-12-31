//! Retain each cell's count and method and freeze the scale before brushing.
use super::*;
use crate::frame::standardize::Method;

#[derive(Default)]
pub(super) struct Support {
    correlation: Option<String>,
    scale: Option<Method>,
}
impl Support {
    pub(super) fn read(
        &mut self,
        build: &Build<'_>,
        i: usize,
        r: &Value,
        d: &mut Dot,
    ) -> Result<()> {
        if build.spec.mode == "correlation" {
            let unknown = d.missing;
            let v = d.y;
            let method = &mut self.correlation;
            let n = build.numeric(r, i, "pair_count_field")?;
            ensure!(
                n >= 0. && n.fract() == 0. && n <= 9_007_199_254_740_991.,
                "第 {} 行的配对数必须是可精确表示的非负整数",
                i + 1
            );
            ensure!(
                unknown || ((-1.0..=1.0).contains(&v) && n >= 2.),
                "第 {} 行相关系数须在 -1 至 1 之间，且有至少两条有效配对",
                i + 1
            );
            d.weight = Some(n);
            if !build.get("pair_method_field").is_empty() {
                let m = build.label(r, i, "pair_method_field")?;
                let name = match m.to_ascii_lowercase().as_str() {
                    "spearman" => "Spearman".to_owned(),
                    "pearson" => "Pearson".to_owned(),
                    _ => m,
                };
                ensure!(
                    name.chars().count() <= 16,
                    "第 {} 行的相关方法超过 16 个字符，请先整理方法名称",
                    i + 1
                );
                ensure!(
                    method.as_ref().is_none_or(|prior| prior == &name),
                    "第 {} 行的相关方法与此前不同，请按方法筛选后分别制图",
                    i + 1
                );
                *method = Some(name);
            }
            if !build.get("pair_status_field").is_empty() {
                d.reason = build.label(r, i, "pair_status_field")?;
            }
        } else if build.spec.mode == "standardized" {
            let col = build.get("measure_field");
            let n = number(&r[format!("{col}_n")])
                .filter(|n| n.fract() == 0. && (0.0..=9_007_199_254_740_991.).contains(n))
                .with_context(|| format!("第 {} 行的有效行数无效", i + 1))?;
            let m = serde_json::from_value::<Method>(r[format!("{col}_method")].clone())
                .with_context(|| format!("第 {} 行的换算方法无法核对", i + 1))?;
            ensure!(
                self.scale.is_none_or(|v| v == m),
                "第 {} 行与其他行的换算方法不同，请按方法筛选后分别制图",
                i + 1
            );
            self.scale = Some(m);
            let reason = text(r, &format!("{col}_status"));
            ensure!(
                !reason.is_empty()
                    && reason.chars().count() <= 80
                    && ((reason == "已计算") != d.missing),
                "第 {} 行的计算情况与换算值不符",
                i + 1
            );
            ensure!(
                d.missing
                    || (n >= if m == Method::Share { 1. } else { 2. }
                        && (!m.unit_interval() || (0.0..=1.0).contains(&d.y))),
                "第 {} 行的有效行数或换算值超出该方法的范围",
                i + 1
            );
            d.weight = Some(n);
            d.reason = reason.to_owned();
        }
        Ok(())
    }
}

impl Build<'_> {
    pub(super) fn heat(
        &mut self,
        mut groups: aggregate::Grouped,
        nx: usize,
        ny: usize,
        support: Support,
    ) -> Result<Vec<Dot>> {
        ensure!(
            nx <= 28 && ny <= 20,
            "热图为 {ny} 行 × {nx} 列，请先筛选到 20 行和 28 列以内"
        );
        let undefined = groups.values().filter(|d| d.missing).count();
        self.details["empty_cells"] = json!(nx * ny - groups.len());
        self.details["undefined_cells"] = json!(undefined);
        let by_row = self.spec.mode == "row";
        if matches!(self.spec.mode.as_str(), "row" | "column") {
            let mut totals = BTreeMap::<String, f64>::new();
            for ((col, row), d) in &groups {
                ensure!(d.y >= 0., "存在负数，不能换算行列占比。请显示原值。");
                *totals
                    .entry(if by_row { row } else { col }.clone())
                    .or_default() += d.y;
            }
            for ((col, row), d) in &mut groups {
                if d.missing {
                    continue;
                }
                let n = totals[if by_row { row } else { col }];
                ensure!(
                    n.is_finite() && n > 0.,
                    "行或列的合计为零或溢出，无法计算占比，请选择原值"
                );
                d.raw = Some(d.y);
                d.y /= n;
            }
        }

        let mode = self.spec.mode.as_str();
        let label = if let Some(m) = support.scale {
            self.details["scale_method"] = json!(m);
            m.metric().meaning().label
        } else {
            match mode {
                "correlation" => "相关系数 −1 至 1",
                "row" => "行内占比",
                "column" => "列内占比",
                _ => "原始数值",
            }
        };
        self.spec.note = format!("{label} · 斜纹为缺值或未定义");
        if let Some(method) = support.correlation {
            self.spec.note = format!("{method} · {}", self.spec.note);
            self.details["correlation_method"] = json!(method);
        }
        let obs = groups
            .values()
            .filter(|d| !d.missing)
            .map(|d| d.y.abs())
            .fold(0., f64::max);
        let negative = groups.values().any(|d| !d.missing && d.y < 0.);
        self.details["max_abs"] = json!(obs);
        let (peak, signed) = match mode {
            "row" | "column" => (1., false),
            "correlation" => (1., true),
            _ => {
                let fixed = number(&self.c["heat_limit"]).unwrap_or_default();
                let unit = support.scale.is_some_and(Method::unit_interval);
                let peak = if fixed > 0. {
                    fixed
                } else if unit {
                    1.
                } else {
                    obs
                };
                let signed = match self.get("heat_domain") {
                    "positive" => false,
                    "signed" => true,
                    _ => negative || (support.scale.is_some() && !unit),
                };
                ensure!(
                    signed || !negative,
                    "图中有负值，请使用正负对称色阶或按数据确定"
                );
                ensure!(
                    peak >= obs,
                    "热图有值的绝对值为 {obs}，超过指定色阶上限 {peak}。请提高上限或设为 0 按数据确定"
                );
                (peak, signed)
            }
        };
        self.spec.heat_limit = Some(peak);
        self.spec.heat_signed = signed;
        Ok(groups.into_values().collect())
    }
}
