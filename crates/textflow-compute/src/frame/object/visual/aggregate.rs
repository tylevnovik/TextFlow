use super::*;
type Grouped = BTreeMap<(String, String), Dot>;
impl Build<'_> {
    pub(super) fn aggregate(&mut self, items: &[(usize, &Value)]) -> Result<Vec<Dot>> {
        let mut groups = Grouped::new();
        let mut method = None;
        let combine = if self.ty == Family::Flow {
            "sum"
        } else {
            text(self.c, "combine")
        };
        let focus = text(self.c, "series_focus");
        for &(i, r) in items {
            check_step(self.control, i)?;
            let (label, series, x) = match self.ty {
                Family::Trend => {
                    let x = self.numeric(r, i, "year_field")?;
                    if self.spec.mode != "ordered" {
                        ensure!(
                            x.fract() == 0. && (1.0..=9999.).contains(&x),
                            "第 {} 行不是有效公历年份，请选有序数轴或先转换年份",
                            i + 1
                        );
                    }
                    (
                        if x == 0. { "0".into() } else { x.to_string() },
                        self.label(r, i, "series_field")?,
                        Some(x),
                    )
                }
                Family::Heatmap => (
                    self.label(r, i, "column_field")?,
                    self.label(r, i, "row_field")?,
                    None,
                ),
                Family::Bars => (
                    self.label(r, i, "label_field")?,
                    self.label(r, i, "series_field")?,
                    None,
                ),
                Family::Flow => (
                    self.label(r, i, "from_field")?,
                    self.label(r, i, "to_field")?,
                    None,
                ),
                _ => unreachable!(),
            };
            if self.ty == Family::Trend
                && !self.get("series_field").is_empty()
                && !focus.is_empty()
                && focus != series
            {
                self.omitted += 1;
                continue;
            }
            let unknown = self.ty == Family::Heatmap
                && self.get("plot_missing") == "hatch"
                && missing(&r[self.get("measure_field")]);
            let v = if unknown {
                0.
            } else {
                self.numeric(r, i, "measure_field")?
            };
            if self.ty == Family::Flow {
                ensure!(v >= 0., "第 {} 行流量为负，请明确转移方向后使用正值", i + 1);
                if v == 0. {
                    self.omitted += 1;
                    continue;
                }
            }
            if self.spec.mode == "stacked" || self.ty == Family::Bars && self.c["share"] == true {
                ensure!(
                    v >= 0.,
                    "第 {} 行为负值，不能按非负堆积或占比显示，请使用并排条柱",
                    i + 1
                );
            }
            let d = groups
                .entry((label.clone(), series.clone()))
                .or_insert_with(|| Dot {
                    label,
                    series,
                    x,
                    ..Default::default()
                });
            d.missing = unknown;
            if self.ty == Family::Heatmap && self.spec.mode == "correlation" {
                let n = self.numeric(r, i, "pair_count_field")?;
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
                if !self.get("pair_method_field").is_empty() {
                    let m = self.label(r, i, "pair_method_field")?;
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
                    method = Some(name);
                }
                if !self.get("pair_status_field").is_empty() {
                    d.reason = self.label(r, i, "pair_status_field")?;
                }
            }
            if self.ty == Family::Bars && !self.get("lower_field").is_empty() {
                let lo = self.numeric(r, i, "lower_field")?;
                let hi = self.numeric(r, i, "upper_field")?;
                ensure!(
                    lo <= v && v <= hi,
                    "第 {} 行的上下界没有包含实际数值",
                    i + 1
                );
                d.lo = Some(lo);
                d.hi = Some(hi);
            }
            if d.src.is_empty() {
                d.y = v;
            } else {
                match combine {
                    "sum" | "mean" => d.y += v,
                    "max" => d.y = d.y.max(v),
                    _ => bail!(
                        "「{} · {}」的第 {}、{} 行位置重复，请指定合并方式或增加系列列",
                        d.label,
                        d.series,
                        d.src[0] + 1,
                        i + 1
                    ),
                }
            }
            d.src.push(i);
        }
        ensure!(!groups.is_empty(), "没有可用记录，请检查指定系列或数值");
        ensure!(
            groups.len() <= 4096,
            "有 {} 个不同位置，请先筛选到 4096 个以内",
            groups.len()
        );
        if combine == "mean" {
            for d in groups.values_mut() {
                d.y /= d.src.len() as f64;
            }
        }
        self.details["combine"] = json!(combine);
        self.details["merged_rows"] = json!(items.len() - self.omitted - groups.len());
        let nx = groups.keys().map(|t| &t.0).collect::<BTreeSet<_>>().len();
        let ny = groups.keys().map(|t| &t.1).collect::<BTreeSet<_>>().len();
        match self.ty {
            Family::Trend => self.trend(groups),
            Family::Heatmap => {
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
                        ensure!(n > 0., "行或列的合计为零，无法计算占比，请选择原值");
                        d.raw = Some(d.y);
                        d.y /= n;
                    }
                }
                self.spec.note = format!(
                    "{} · 斜纹为缺值或未定义",
                    match self.spec.mode.as_str() {
                        "correlation" => "相关系数 −1 至 1",
                        "row" => "行内占比",
                        "column" => "列内占比",
                        _ => "原始数值",
                    }
                );
                if let Some(method) = method {
                    self.spec.note = format!("{method} · {}", self.spec.note);
                    self.details["correlation_method"] = json!(method);
                }
                Ok(groups.into_values().collect())
            }
            Family::Flow => {
                ensure!(
                    nx.max(ny) <= 12 && groups.len() <= 96,
                    "流向图两侧最多各 12 项、96 条流向，请先合并或选择类别"
                );
                let n = groups.values().map(|v| v.y).sum::<f64>();
                self.details["total_flow"] = json!(n);
                self.spec.note = "同一起点与终点的量相加 · 左侧圆点可回查".into();
                Ok(groups.into_values().collect())
            }
            Family::Bars => {
                ensure!(
                    nx <= 24 && groups.len() <= 96,
                    "请先筛选到 24 个类别和 96 根条柱以内"
                );
                let mut totals = BTreeMap::<String, f64>::new();
                for d in groups.values() {
                    *totals.entry(d.label.clone()).or_default() += d.y;
                }
                let share = self.c["share"] == true;
                let mut order = totals.keys().cloned().collect::<Vec<_>>();
                if self.get("bar_order") == "value" {
                    order.sort_by(|a, b| totals[b].total_cmp(&totals[a]));
                }
                let mut levels = vec![0.; order.len()];
                for d in groups.values_mut() {
                    let i = order.iter().position(|name| name == &d.label).unwrap();
                    d.x = Some(i as f64);
                    if share {
                        let n = totals[&d.label];
                        ensure!(n > 0., "「{}」整体为零，无法计算占比", d.label);
                        d.raw = Some(d.y);
                        d.y /= n;
                    }
                    if self.spec.mode == "stacked" {
                        d.lo = Some(levels[i]);
                        d.weight = Some(d.y);
                        levels[i] += d.y;
                        d.y = levels[i];
                    }
                }
                self.spec.note = if share {
                    "占比 · 分母为同一类别全部系列之和"
                } else if self.spec.mode == "stacked" {
                    "堆积 · 纵轴为累计值"
                } else {
                    "并排 · 零线为共同基准"
                }
                .into();
                Ok(groups.into_values().collect())
            }
            _ => unreachable!(),
        }
    }
    fn trend(&mut self, groups: Grouped) -> Result<Vec<Dot>> {
        let mut series = BTreeMap::<String, Vec<Dot>>::new();
        for d in groups.into_values() {
            series.entry(d.series.clone()).or_default().push(d);
        }
        let ordered = self.spec.mode == "ordered";
        let min = series
            .values()
            .flatten()
            .filter_map(|d| d.x)
            .fold(f64::INFINITY, f64::min);
        let max = series
            .values()
            .flatten()
            .filter_map(|d| d.x)
            .fold(f64::NEG_INFINITY, f64::max);
        let length = if ordered {
            0
        } else {
            (max - min + 1.) as usize
        };
        ensure!(
            series.len() <= 8,
            "请在指定系列里填写一项，或先筛选到 8 条线以内"
        );
        let width = if ordered {
            1
        } else {
            limit(self.c, "moving", 1, 30)?
        };
        let mut out = vec![];
        let mut stack = BTreeMap::<i32, f64>::new();
        let mut absent = 0;
        let mut links = 0;
        for (tag, mut values) in series {
            if !ordered {
                absent += length - values.len();
                if self.spec.gap == "zero" {
                    ensure!(
                        length + out.len() <= 4096,
                        "补零后超过 4096 个点，请缩小年份范围"
                    );
                    let known = values
                        .iter()
                        .map(|d| d.x.unwrap() as i32)
                        .collect::<HashSet<_>>();
                    for year in (min as i32)..=(max as i32) {
                        if !known.contains(&year) {
                            self.added += 1;
                            values.push(Dot {
                                x: Some(year as f64),
                                label: year.to_string(),
                                series: tag.clone(),
                                missing: true,
                                ..Default::default()
                            });
                        }
                    }
                }
                if self.spec.mode == "stacked" {
                    ensure!(
                        values.len() == length,
                        "各系列年份不齐，堆积前请补齐或明确选择缺年补零"
                    );
                }
            }
            values.sort_by(|a, b| a.x.unwrap().total_cmp(&b.x.unwrap()));
            let mut start = 0;
            for i in 0..values.len() {
                let v = &values[i];
                let x = v.x.unwrap();
                if i > 0 && x - values[i - 1].x.unwrap() > 1. {
                    start = i;
                }
                let slice = &values[start.max((i + 1).saturating_sub(width))..=i];
                let y = slice.iter().map(|d| d.y).sum::<f64>() / slice.len() as f64;
                let mut dot = Dot {
                    label: v.label.clone(),
                    series: tag.clone(),
                    x: Some(x),
                    y,
                    raw: Some(v.y),
                    missing: v.missing,
                    ..Default::default()
                };
                for d in slice {
                    links += d.src.len();
                    ensure!(links <= 400_000, "滚动窗口产生过多记录，请缩小窗口或范围");
                    dot.src.extend_from_slice(&d.src);
                }
                if self.spec.mode == "stacked" {
                    let level = stack.entry(x as i32).or_default();
                    dot.lo = Some(*level);
                    dot.weight = Some(y);
                    *level += y;
                    dot.y = *level;
                }
                out.push(dot);
            }
        }
        self.details["unobserved_years"] = json!(absent);
        self.spec.note = if ordered {
            "按数轴顺序连接 · 不补点".into()
        } else {
            let gap = match self.spec.gap.as_str() {
                "zero" => "显式补零",
                "connect" => "跨年连接",
                _ => "断线",
            };
            format!(
                "缺年 {absent} 处 · {gap}{}",
                if width > 1 {
                    format!(" · 连续近 {width} 年均值")
                } else {
                    String::new()
                }
            )
        };
        Ok(out)
    }
}
