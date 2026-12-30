use super::*;
impl Build<'_> {
    pub(super) fn network(&mut self, items: &[(usize, &Value)]) -> Result<Vec<Dot>> {
        let threshold = number(&self.c["edge_min"]).context("缺少边阈值")?;
        let directed = items[0].1["directed"]
            .as_bool()
            .context("请使用经过映射的网络")?;
        let mut all = BTreeSet::new();
        let mut edges = vec![];
        for &(i, r) in items {
            check_step(self.control, i)?;
            ensure!(r["directed"] == directed, "图中方向口径不一致");
            let a = text(r, "source");
            let b = text(r, "target");
            let y = number(&r["weight"])
                .filter(|n| *n > 0.)
                .context("网络图需要正边权")?;
            all.insert(a);
            all.insert(b);
            if y >= threshold {
                edges.push(Dot {
                    label: a.into(),
                    series: b.into(),
                    y,
                    src: vec![i],
                    ..Default::default()
                });
            }
        }
        let centre = self.get("centre");
        if !centre.is_empty() {
            ensure!(all.contains(centre), "没有找到指定的中心节点「{centre}」");
            let mut included = HashSet::from([centre.to_owned()]);
            for _ in 0..limit(self.c, "depth", 1, 4)? {
                let mut next = HashSet::new();
                for d in &edges {
                    if included.contains(&d.label) {
                        next.insert(d.series.clone());
                    }
                    if included.contains(&d.series)
                        && (!directed || self.c["outgoing_only"] != true)
                    {
                        next.insert(d.label.clone());
                    }
                }
                included.extend(next);
            }
            edges.retain(|d| included.contains(&d.label) && included.contains(&d.series));
        }
        edges.sort_by(|a, b| {
            b.y.total_cmp(&a.y)
                .then_with(|| (&a.label, &a.series).cmp(&(&b.label, &b.series)))
        });
        let mut kept = HashSet::new();
        let cap = limit(self.c, "edge_limit", 1, 128)?;
        let mut picture = vec![];
        for d in edges {
            let n = usize::from(!kept.contains(&d.label))
                + usize::from(d.label != d.series && !kept.contains(&d.series));
            if kept.len() + n > 36 {
                continue;
            }
            kept.insert(d.label.clone());
            kept.insert(d.series.clone());
            picture.push(d);
            if picture.len() == cap {
                break;
            }
        }
        ensure!(
            centre.is_empty() || kept.contains(centre),
            "中心节点未进入显示范围，请调低阈值或缩小邻域"
        );
        self.spec.directed = directed;
        self.omitted = items.len() - picture.len();
        self.spec.note = format!(
            "按边权选取 · 未显示 {} 点 · 不改变上游计算",
            all.len() - kept.len()
        );
        self.details["vertices"] = json!(kept.len());
        self.details["input_vertices"] = json!(all.len());
        Ok(picture)
    }
}
