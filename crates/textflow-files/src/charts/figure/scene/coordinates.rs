//! Snapshot numerical scales on the full figure. A filtered table carries
//! only its own labels and integer slots. Other series names are not embedded
//! in the view specification.
use super::*;

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Scale {
    pub(super) lo: f64,
    pub(super) hi: f64,
    pub(super) log: bool,
    pub(super) fixed: bool,
}
impl Scale {
    fn rounded(mut self) -> Self {
        if self.log {
            return self;
        }
        let span = self.hi - self.lo;
        let base = 10f64.powf((span / 5.).log10().floor());
        for mult in [1., 1.2, 1.5, 2., 2.5, 3., 4., 5., 6., 8., 10., 12.] {
            let step = base * mult;
            let first = (self.lo / step).floor() * step;
            let last = first + step * 5.;
            if first.is_finite() && last.is_finite() && first <= self.lo && last >= self.hi {
                self.lo = first;
                self.hi = last;
                break;
            }
        }
        self
    }
    fn new(values: impl IntoIterator<Item = f64>, log: bool, zero: bool, pad: f64) -> Result<Self> {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for n in values {
            ensure!(!log || n > 0., "使用对数刻度时所有值必须为正");
            let v = if log { n.log10() } else { n };
            lo = lo.min(v);
            hi = hi.max(v);
        }
        ensure!(lo.is_finite() && hi.is_finite(), "当前范围没有有效数值");
        if !log && zero {
            lo = lo.min(0.);
            hi = hi.max(0.)
        }
        if hi <= lo {
            let delta = if lo == 0. || log {
                1.
            } else {
                lo.abs().min(10.).max(lo.abs() * 0.05)
            };
            lo -= delta;
            hi += delta;
        }
        let delta = (hi - lo) * pad;
        if !zero || lo < 0. {
            lo -= delta;
        }
        if !zero || hi > 0. {
            hi += delta;
        }
        Ok(Self {
            lo,
            hi,
            log,
            fixed: false,
        })
    }
    fn unit(&self, v: f64) -> f64 {
        let n = if self.log { v.log10() } else { v };
        (n - self.lo) / (self.hi - self.lo)
    }
    pub(super) fn x(&self, n: f64) -> f64 {
        LEFT + W * self.unit(n)
    }
    pub(super) fn y(&self, n: f64) -> f64 {
        BOTTOM - H * self.unit(n)
    }
    pub(super) fn tick(&self, t: f64) -> f64 {
        let n = self.lo + (self.hi - self.lo) * t;
        if self.log {
            10f64.powf(n)
        } else if n.abs() < 1.0e-12 * (self.hi - self.lo) {
            0.
        } else {
            n
        }
    }
}

impl Scale {
    fn check(self, log: bool, name: &str) -> Result<()> {
        ensure!(
            log == self.log
                && self.lo < self.hi
                && [self.lo, self.hi]
                    .into_iter()
                    .all(|n| n.is_finite() && n.abs() <= 1e102),
            "{name}范围无效。请检查数据、单位和刻度"
        );
        if log {
            ensure!(
                self.tick(0.) > 0. && self.tick(1.).is_finite(),
                "{name}对数刻度超出可绘制范围"
            );
        }
        Ok(())
    }
    /// Short number formatting is fine until two distinct ticks round to
    /// the same label. Increase precision or stop rather than truncate the
    /// exponent or show the same quantity at several heights.
    pub(super) fn labels(self, years: bool) -> Result<[String; 6]> {
        let values: [f64; 6] = std::array::from_fn(|i| {
            let value = self.tick(i as f64 / 5.);
            if years { value.round() } else { value }
        });
        ensure!(
            years || values.windows(2).all(|p| p[0] < p[1]),
            "刻度超出数值精度，请扩大范围"
        );
        let fits = |s: &[String; 6]| {
            s.iter().all(|v| v.len() <= 13)
                && s.windows(2)
                    .enumerate()
                    .all(|(i, p)| p[0] != p[1] || values[i] == values[i + 1])
        };
        let base = values.map(num);
        if fits(&base) {
            return Ok(base);
        }
        for precision in 0..=11 {
            for exponential in [false, true] {
                let labels = values.map(|n| {
                    if n == 0. {
                        "0".into()
                    } else if exponential {
                        format!("{n:.precision$e}")
                    } else {
                        format!("{n:.precision$}")
                    }
                });
                if fits(&labels)
                    && labels.iter().zip(values).all(|(l, n)| {
                        l.parse::<f64>()
                            .is_ok_and(|v| (v - n).abs() <= (self.tick(1.) - self.tick(0.)) * 0.001)
                    })
                {
                    return Ok(labels);
                }
            }
        }
        anyhow::bail!(
            "当前数值过于接近，刻度难以区分。请扩大坐标轴范围，或先用计算列减去共同的基准值"
        )
    }
    fn contains(self, n: f64) -> bool {
        let t = self.unit(n);
        (-1e-12..=1. + 1e-12).contains(&t)
    }
    fn fixed(lo: f64, hi: f64, log: bool) -> Self {
        Self {
            lo: if log { lo.log10() } else { lo },
            hi: if log { hi.log10() } else { hi },
            log,
            fixed: true,
        }
    }
}

fn range(c: &Value, key: &str, log: bool, years: bool) -> Result<Option<Scale>> {
    let name = if key == "x_range" { "横轴" } else { "纵轴" };
    if c[key].is_null() {
        return Ok(None);
    }
    let raw = c[key]
        .as_str()
        .context("请用两个点分隔坐标轴的两端数值")?
        .trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let (a, b) = raw
        .split_once("..")
        .with_context(|| format!("{name}范围请用两个点分隔，如 0..100"))?;
    let parse = |s: &str| {
        s.trim()
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite() && x.abs() <= 1e100)
            .with_context(|| format!("{name}范围需要两个有限数值"))
    };
    let (lo, hi) = (parse(a)?, parse(b)?);
    ensure!(lo < hi, "{name}下限须小于上限");
    ensure!(!log || lo > 0., "{name}使用对数时，下限必须为正数");
    ensure!(
        !years || (lo.fract() == 0. && hi.fract() == 0.),
        "年度横轴的两端应填整数年份"
    );
    let scale = Scale::fixed(lo, hi, log);
    scale.check(log, name)?;
    Ok(Some(scale))
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Coordinates {
    pub(super) x: Option<Scale>,
    pub(super) y: Scale,
    pub(super) size_max: f64,
    pub(super) series: usize,
    pub(super) categories: usize,
    pub(super) marks: usize,
}

fn with_axes(ty: Family) -> bool {
    matches!(
        ty,
        Family::Scatter | Family::Trend | Family::Bars | Family::Distribution
    )
}
fn points(ty: Family) -> bool {
    matches!(ty, Family::Scatter | Family::Trend)
}

pub fn validate_ranges(key: &str, c: &Value) -> Result<()> {
    let ty = family(key).context("未登记图表类型")?;
    if !with_axes(ty) || key == "curve_plot" {
        return Ok(());
    }
    if points(ty) {
        range(
            c,
            "x_range",
            c["x_log"] == true,
            ty == Family::Trend && c["plot_mode"] != "ordered",
        )?;
    }
    if let Some(y) = range(c, "y_range", c["y_log"] == true, false)?
        && (c["plot_mode"] == "stacked"
            || ty == Family::Bars
            || ty == Family::Distribution && c["plot_mode"] != "box")
    {
        ensure!(y.contains(0.), "条柱、直方和堆积图的纵轴需包含零基线");
    }
    Ok(())
}

fn bounds(d: &Datum, kind: Family, mode: &str) -> impl Iterator<Item = f64> {
    let box_plot = kind == Family::Distribution && mode == "box";
    let interval = kind != Family::Distribution || box_plot;
    [
        d.y,
        if interval { d.lo } else { None },
        if interval { d.hi } else { None },
        if box_plot { d.x } else { None },
        if box_plot { d.raw } else { None },
    ]
    .into_iter()
    .flatten()
}
fn series_name<'a>(kind: Family, s: &Spec, d: &'a Datum) -> &'a str {
    if kind == Family::Distribution && s.mode == "box" {
        &d.label
    } else {
        &d.series
    }
}
fn position(kind: Family, s: &Spec, d: &Datum) -> Result<usize> {
    if kind == Family::Distribution && s.mode == "box" {
        return Ok(d.slot.unwrap_or(d.row));
    }
    let x = d.x()?;
    ensure!(
        x.fract() == 0. && (0.0..48.0).contains(&x),
        "分类轴位置越界"
    );
    Ok(x as usize)
}
impl Coordinates {
    pub(super) fn check(self, s: &Spec, ty: Family) -> Result<()> {
        ensure!(
            with_axes(ty) && points(ty) == self.x.is_some(),
            "图表与保存的坐标轴不匹配"
        );
        ensure!(
            (1..=8).contains(&self.series) && (0.0..=1e100).contains(&self.size_max),
            "图表系列或点大小范围无效"
        );
        ensure!(
            if points(ty) {
                self.categories == 0
            } else {
                (1..=48).contains(&self.categories)
            },
            "分类轴的范围无效"
        );
        if let Some(x) = self.x {
            x.check(s.x_log, "横轴")?;
            x.labels(s.key == "trend_plot" && s.mode != "ordered")?;
        }
        self.y.check(s.y_log, "纵轴")?;
        self.y.labels(false)?;
        if s.key == "curve_plot" {
            ensure!(
                self.x == Some(Scale::fixed(0., 1., false))
                    && self.y == Scale::fixed(0., 1., false),
                "评价曲线的横纵轴须为 0 至 1"
            );
        }
        if s.mode == "stacked"
            || ty == Family::Bars
            || ty == Family::Distribution && s.mode != "box"
        {
            ensure!(self.y.contains(0.), "图表的纵轴缺少零基线");
        }
        Ok(())
    }

    fn fit(s: &Spec, ty: Family, data: &[Datum], c: &Value) -> Result<Self> {
        let xy = points(ty);
        let scatter = ty == Family::Scatter;
        let years = ty == Family::Trend && s.mode != "ordered";
        let fixed = s.key == "curve_plot";
        let unit = Scale::fixed(0., 1., false);
        let x = if !xy {
            None
        } else if fixed {
            Some(unit)
        } else if let Some(v) = range(c, "x_range", s.x_log, years)? {
            Some(v)
        } else {
            let samples = data.iter().map(Datum::x).collect::<Result<Vec<_>>>()?;
            if years && samples.iter().all(|&n| n == samples[0]) {
                Some(Scale {
                    lo: samples[0] - 1.,
                    hi: samples[0] + 1.,
                    log: false,
                    fixed: false,
                })
            } else {
                Some(Scale::new(
                    samples,
                    s.x_log,
                    false,
                    if scatter { 0.05 } else { 0. },
                )?)
            }
        };
        let y = if fixed {
            unit
        } else if let Some(v) = range(c, "y_range", s.y_log, false)? {
            v
        } else {
            let zero = s.mode == "stacked"
                || ty == Family::Bars
                || ty == Family::Distribution && s.mode != "box";
            Scale::new(
                data.iter().flat_map(|d| bounds(d, ty, &s.mode)),
                s.y_log,
                zero,
                if xy { 0.075 } else { 0.11 },
            )?
            .rounded()
        };
        let mut categories = 0;
        if !xy {
            for d in data {
                categories = categories.max(position(ty, s, d)? + 1);
            }
        }
        let series = data
            .iter()
            .map(|d| series_name(ty, s, d))
            .collect::<BTreeSet<_>>()
            .len();
        let size_max = if scatter {
            data.iter().filter_map(|p| p.weight).fold(0., f64::max)
        } else {
            0.
        };
        Ok(Self {
            x,
            y,
            size_max,
            series,
            categories,
            marks: data.len(),
        })
    }
    pub(super) fn resolve(s: &Spec, ty: Family, data: &[Datum]) -> Result<Self> {
        ensure!(!data.is_empty(), "图表没有有效数据");
        let r = if let Some(domain) = s.coordinates {
            domain
        } else {
            Self::fit(s, ty, data, &Value::Null)?
        };
        r.check(s, ty)?;
        ensure!(
            (data.len()..=4096).contains(&r.marks),
            "图元数量超出原图范围"
        );
        let mut orders = BTreeSet::new();
        let mut names = BTreeMap::new();
        for d in data {
            if let Some(x) = r.x {
                let n = d.x()?;
                ensure!(
                    x.contains(n),
                    "横轴范围未包含第 {} 项的 {n}。请扩大范围，或先筛选数据",
                    d.row + 1
                );
            } else {
                ensure!(position(ty, s, d)? < r.categories, "分类轴位置与快照不符");
            }
            for n in bounds(d, ty, &s.mode) {
                ensure!(
                    r.y.contains(n),
                    "纵轴范围未包含第 {} 项的 {n}。请扩大范围，或先筛选数据",
                    d.row + 1
                );
            }
            if ty == Family::Scatter
                && let Some(v) = d.weight
            {
                ensure!((0.0..=r.size_max).contains(&v), "点大小与保存的范围不一致");
            }
            if s.coordinates.is_some() {
                let slot = d.slot.context("没有原始系列编号")?;
                if ty == Family::Trend {
                    let order = d.order.context("缺少原图中的连接次序")?;
                    ensure!(
                        order < r.marks && orders.insert((slot, order)),
                        "点的系列内次序重复或超出原图"
                    );
                }
                let name = series_name(ty, s, d);
                ensure!(
                    slot < r.series && names.insert(name, slot).is_none_or(|n| n == slot),
                    "系列编号与保存的图例不符"
                );
            }
        }
        ensure!(
            names.values().collect::<BTreeSet<_>>().len() == names.len(),
            "不同系列使用了同一个编号"
        );
        Ok(r)
    }
}

/// Called when building the chart and when restyling a cached mark table.
/// No incoming table is modified and no series names are copied to a row
/// belonging to another series.
pub fn calibrate(s: &mut Spec, rows: &mut [Value], c: &Value) -> Result<()> {
    let ty = family(&s.key).context("未知的图表类型")?;
    if !with_axes(ty) {
        return Ok(());
    }
    ensure!(
        (1..=4096).contains(&rows.len()),
        "没有有效图元或超出图表容量"
    );
    validate_ranges(&s.key, c)?;
    let mut data = rows
        .iter()
        .enumerate()
        .map(|(i, r)| Datum::read(i, r))
        .collect::<Result<Vec<_>>>()?;
    let names = data
        .iter()
        .map(|d| series_name(ty, s, d).to_owned())
        .collect::<BTreeSet<_>>();
    let slots = names
        .into_iter()
        .enumerate()
        .map(|(i, k)| (k, i))
        .collect::<BTreeMap<_, _>>();
    for (row, d) in rows.iter_mut().zip(&mut data) {
        let slot = slots[series_name(ty, s, d)];
        row["series_slot"] = slot.into();
        d.slot = Some(slot);
    }
    if ty == Family::Trend {
        let mut series = BTreeMap::<usize, Vec<_>>::new();
        for d in &data {
            series.entry(d.slot.unwrap()).or_default().push(d.row);
        }
        for ids in series.values_mut() {
            ids.sort_by(|&i, &j| data[i].compare(&data[j], s.key == "curve_plot"));
            for (order, &row) in ids.iter().enumerate() {
                rows[row]["point_order"] = order.into();
                data[row].order = Some(order);
            }
        }
    }
    s.coordinates = Some(Coordinates::fit(s, ty, &data, c)?);
    Coordinates::resolve(s, ty, &data)?;
    Ok(())
}

#[cfg(test)]
mod tests;
