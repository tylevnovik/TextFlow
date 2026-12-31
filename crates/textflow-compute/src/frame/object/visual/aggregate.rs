use super::*;
pub(super) type Grouped = BTreeMap<(String, String), Dot>;
impl Build<'_> {
    pub(super) fn aggregate(&mut self, items: &[(usize, &Value)]) -> Result<Vec<Dot>> {
        let mut groups = Grouped::new();
        let mut support = heat::Support::default();
        let combine = if self.ty == Family::Flow {
            "sum"
        } else {
            text(self.c, "combine")
        };
        let focus = text(self.c, "series_focus");
        // Keep the coverage of the original table when focusing on a series.
        // No other series may silently stand in for a missing measurement.
        let within_year = self.ty == Family::Trend
            && self.spec.mode != "ordered"
            && self.spec.gap == "observed_zero";
        ensure!(
            !within_year || self.missing.is_empty(),
            "有 {} 行缺值。按年补零前请补齐或显式筛除这些记录，避免把未知数值当成零",
            self.missing.len()
        );
        let mut years = BTreeSet::new();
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
                if within_year {
                    self.numeric(r, i, "measure_field")?;
                    years.insert(x.unwrap() as i32);
                }
                self.omitted += 1;
                continue;
            }
            if self.ty == Family::Trend && self.spec.mode != "ordered" {
                years.insert(x.unwrap() as i32);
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
            if self.ty == Family::Heatmap {
                support.read(self, i, r, d)?;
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
            Family::Trend => self.trend(groups, &years),
            Family::Heatmap => self.heat(groups, nx, ny, support),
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
    fn trend(&mut self, groups: Grouped, years: &BTreeSet<i32>) -> Result<Vec<Dot>> {
        let mut series = BTreeMap::<String, Vec<Dot>>::new();
        for d in groups.into_values() {
            series.entry(d.series.clone()).or_default().push(d);
        }
        let ordered = self.spec.mode == "ordered";
        let within_year = self.spec.gap == "observed_zero";
        let min = years.first().copied().unwrap_or(1);
        let max = years.last().copied().unwrap_or(0);
        let length = (max - min + 1) as usize;
        let filled = if within_year { years.len() } else { length };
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
                if self.spec.gap == "zero" || within_year {
                    ensure!(
                        filled + out.len() <= 4096,
                        "补零后超过 4096 个点，请缩小年份范围"
                    );
                    let known = values
                        .iter()
                        .map(|d| d.x.unwrap() as i32)
                        .collect::<HashSet<_>>();
                    for year in min..=max {
                        if !known.contains(&year) && (!within_year || years.contains(&year)) {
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
                        values.len() == filled,
                        "各系列年份不齐，堆积前请补齐或在「缺失年份」里选择补零范围"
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
                    raw: (!v.missing).then_some(v.y),
                    missing: v.missing,
                    reason: if v.missing {
                        if within_year {
                            "当年有其他系列记录，本系列无记录，按零计算"
                        } else {
                            "当年无本系列记录，按零计算"
                        }
                        .into()
                    } else {
                        String::new()
                    },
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
        if !ordered {
            self.details["observed_years"] = json!(years.len());
            self.details["absent_years"] = json!(length - years.len());
            self.details["absent_year_sample"] = json!(
                (min..=max)
                    .filter(|y| !years.contains(y))
                    .take(24)
                    .collect::<Vec<_>>()
            );
        }
        self.spec.note = if ordered {
            "按数轴顺序连接 · 不补点".into()
        } else {
            let gap = match self.spec.gap.as_str() {
                "observed_zero" => format!(
                    "空心点为年内补零 {} 处 · {} 个无记录年份断线",
                    self.added,
                    length - years.len()
                ),
                "zero" => format!("所有缺年显式补零 {absent} 处 · 空心点标出"),
                "connect" => format!("缺年 {absent} 处 · 跨年连接"),
                _ => format!("缺年 {absent} 处 · 断线"),
            };
            format!(
                "{gap}{}",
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
