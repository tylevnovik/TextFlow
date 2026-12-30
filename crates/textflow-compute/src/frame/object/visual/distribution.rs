use super::*;
fn quantile(values: &[(f64, usize)], p: f64) -> f64 {
    let v = p * (values.len() - 1) as f64;
    let a = values[v.floor() as usize].0;
    let b = values[v.ceil() as usize].0;
    a + (b - a) * v.fract()
}
impl Build<'_> {
    pub(super) fn distribution(&mut self, items: &[(usize, &Value)]) -> Result<Vec<Dot>> {
        let mut groups = BTreeMap::<String, Vec<(f64, usize)>>::new();
        let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
        for &(i, r) in items {
            check_step(self.control, i)?;
            let group = self.label(r, i, "series_field")?;
            let value = self.numeric(r, i, "measure_field")?;
            min = min.min(value);
            max = max.max(value);
            groups.entry(group).or_default().push((value, i));
        }
        let mut out = vec![];
        ensure!(groups.len() <= 8, "分布图最多 8 个系列");
        if self.spec.mode == "box" {
            self.spec.note = "线性插值分位数 · 须止于 1.5 倍四分位距内的观测".into();
            if self.get("x_caption").is_empty() {
                self.spec.x_caption = self.get("series_field").into();
            }
            for (group, mut rows) in groups {
                rows.sort_by(|a, b| a.0.total_cmp(&b.0));
                let q1 = quantile(&rows, 0.25);
                let q3 = quantile(&rows, 0.75);
                let iqr = q3 - q1;
                let bottom = rows.partition_point(|v| v.0 < q1 - 1.5 * iqr);
                let top = rows.partition_point(|v| v.0 <= q3 + 1.5 * iqr);
                let outside = rows.len() - (top - bottom);
                out.push(Dot {
                    label: if group.is_empty() {
                        "全部".into()
                    } else {
                        group
                    },
                    x: Some(rows[bottom].0),
                    lo: Some(q1),
                    hi: Some(q3),
                    raw: Some(rows[top - 1].0),
                    weight: Some(outside as f64),
                    y: quantile(&rows, 0.5),
                    src: rows.into_iter().map(|r| r.1).collect(),
                    ..Default::default()
                });
            }
        } else {
            let count = if min == max {
                1
            } else {
                limit(self.c, "bins", 2, 48)?
            };
            let step = (max - min) / count as f64;
            self.spec.note = "等宽分箱 · 横轴为中点 · 左闭右开，最后一箱含右端点".into();
            if self.get("y_caption").is_empty() {
                self.spec.y_caption = "记录数".into();
            }
            let mut edges = (0..count)
                .map(|j| min + step * j as f64)
                .collect::<Vec<_>>();
            edges.push(max);
            ensure!(
                count == 1 || edges.windows(2).all(|p| p[0] < p[1]),
                "分箱边界精度不足，请减少分箱数"
            );
            self.details["bin_edges"] = json!(edges);
            for (tag, rows) in groups {
                let mut bins = vec![vec![]; count];
                for (v, i) in rows {
                    let j = edges
                        .partition_point(|x| *x <= v)
                        .saturating_sub(1)
                        .min(count - 1);
                    bins[j].push(i);
                }
                for (j, src) in bins.into_iter().enumerate() {
                    let label = ((edges[j] + edges[j + 1]) * 0.5).to_string();
                    out.push(Dot {
                        label,
                        series: tag.clone(),
                        x: Some(j as f64),
                        lo: Some(edges[j]),
                        hi: Some(edges[j + 1]),
                        y: src.len() as f64,
                        src,
                        ..Default::default()
                    });
                }
            }
        }
        Ok(out)
    }
    pub(super) fn scatter(&mut self, items: &[(usize, &Value)]) -> Result<Vec<Dot>> {
        use sha2::{Digest, Sha256};
        let cap = limit(self.c, "point_limit", 2, 4096)?;
        let mut ranked = vec![];
        for &(i, r) in items {
            check_step(self.control, i)?;
            let label = self.label(r, i, "label_field")?;
            let series = self.label(r, i, "series_field")?;
            let x = self.numeric(r, i, "x_field")?;
            let y = self.numeric(r, i, "y_field")?;
            ensure!(
                (!self.spec.x_log || x > 0.) && (!self.spec.y_log || y > 0.),
                "第 {} 行含非正数，无法应用对数刻度",
                i + 1
            );
            let size = if self.get("size_field").is_empty() {
                None
            } else {
                let v = self.numeric(r, i, "size_field")?;
                ensure!(v >= 0., "第 {} 行的大小为负值", i + 1);
                Some(v)
            };
            let mut digest = Sha256::new();
            digest.update(self.spec.seed.to_le_bytes());
            digest.update(serde_json::to_vec(&(&label, &series, x, y, size))?);
            ranked.push((
                digest.finalize(),
                Dot {
                    label: if label.is_empty() {
                        format!("第 {} 行", i + 1)
                    } else {
                        label
                    },
                    series,
                    x: Some(x),
                    y,
                    weight: size,
                    src: vec![i],
                    ..Default::default()
                },
            ));
        }
        let include = self.get("keep_label");
        if !include.is_empty() {
            ensure!(
                !self.get("label_field").is_empty()
                    && ranked.iter().filter(|(_, d)| d.label == include).count() == 1,
                "请用唯一对象编号指定必须保留的点"
            );
        }
        if ranked.len() > cap {
            ranked.sort_by(|a, b| (a.1.label != include, &a.0).cmp(&(b.1.label != include, &b.0)));
            ranked.truncate(cap);
            ranked.sort_by_key(|v| v.1.src[0]);
        }
        self.omitted = items.len() - ranked.len();
        self.spec.note = if self.omitted > 0 {
            format!("按内容抽样 · 种子 {} · 仅显示入选点", self.spec.seed)
        } else {
            "使用上游坐标 · 未进行降维".into()
        };
        Ok(ranked.into_iter().map(|v| v.1).collect())
    }
}
