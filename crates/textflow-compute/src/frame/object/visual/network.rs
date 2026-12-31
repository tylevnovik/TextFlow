use super::*;
use textflow_files::figure::scene::network::{self, Scale, Vertex};

pub(super) fn check(c: &Value, right: Option<&Frame>) -> Result<()> {
    let mode = text(c, "plot_mode");
    ensure!(
        matches!(mode, "force" | "circle" | "fixed"),
        "请选择网络布局"
    );
    let fixed = mode == "fixed";
    let Some(t) = right else {
        ensure!(!fixed, "请给关系网络图接入顶点属性表并指定坐标列");
        return Ok(());
    };
    let id = text(c, "vertex_id_field");
    let group = text(c, "vertex_group_field");
    let size = text(c, "vertex_size_field");
    ensure!(
        fixed || !group.is_empty() || !size.is_empty(),
        "请为顶点属性指定分组、大小或固定坐标，或者断开顶点属性表"
    );
    t.require(id)?;
    let mut fields = HashSet::from([id]);
    for name in [group, size].into_iter().filter(|s| !s.is_empty()) {
        t.require(name)?;
        ensure!(fields.insert(name), "顶点编号、组别和大小不能重复用同一列");
    }
    ensure!(
        matches!(text(c, "vertex_match"), "exact" | "allow_extra"),
        "请选择网络与顶点表的对齐方式"
    );
    if fixed {
        let x = text(c, "vertex_x_field");
        let y = text(c, "vertex_y_field");
        t.require(x)?;
        t.require(y)?;
        ensure!(
            x != y && id != x && id != y,
            "顶点编号、横轴和纵轴请分别指定不同列"
        );
        ensure!(
            matches!(text(c, "vertex_extent"), "fit" | "unit"),
            "请选择顶点坐标范围"
        );
    }
    Ok(())
}

pub(super) struct Placement {
    vertices: BTreeMap<String, Vertex>,
    pairs: BTreeSet<(String, String)>,
}
impl Placement {
    pub(super) fn write(&self, row: &mut Value, d: &Dot) -> Result<()> {
        self.vertices
            .get(&d.label)
            .context("缺少起点布局")?
            .write(row, "source");
        self.vertices
            .get(&d.series)
            .context("缺少终点布局")?
            .write(row, "target");
        row["reciprocal"] = (d.label != d.series
            && self.pairs.contains(&(d.series.clone(), d.label.clone())))
        .into();
        Ok(())
    }
}

impl Build<'_> {
    pub(super) fn network(
        &mut self,
        items: &[(usize, &Value)],
        attrs: Option<&Frame>,
    ) -> Result<Vec<Dot>> {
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
            ensure!(!a.is_empty() && !b.is_empty(), "网络端点不能为空");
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
        ensure!(
            !picture.is_empty(),
            "没有符合条件的边，请放宽阈值或邻域范围"
        );
        self.spec.directed = directed;
        self.place(&all, &picture, attrs)?;
        self.omitted = items.len() - picture.len();
        self.spec.note = format!(
            "按边权选取 · 未显示 {} 点 · 不改变上游计算",
            all.len() - kept.len()
        );
        let overlaps = self.details["overlapping_vertices"]
            .as_u64()
            .unwrap_or_default();
        if overlaps > 0 {
            self.spec.note = format!("{overlaps} 对顶点接近或重叠 · {}", self.spec.note);
        }
        self.details["vertices"] = json!(kept.len());
        self.details["input_vertices"] = json!(all.len());
        Ok(picture)
    }
}

#[derive(Default)]
struct Attribute {
    row: usize,
    group: String,
    size: Option<f64>,
    position: Option<[f64; 2]>,
}
fn name(v: &Value, i: usize) -> Result<String> {
    let s = match v {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) if n.is_u64() || n.is_i64() => n.to_string(),
        _ => bail!("顶点表第 {} 行的编号或组别须为文本或整数", i + 1),
    };
    ensure!(
        !s.is_empty() && s.len() <= 1024,
        "顶点表第 {} 行的编号或组别为空或过长",
        i + 1
    );
    Ok(s)
}
fn read(
    c: &Value,
    t: &Frame,
    names: &BTreeSet<&str>,
    control: &RunControl,
) -> Result<BTreeMap<String, Attribute>> {
    let mut parsed = BTreeMap::new();
    let mut seen = HashSet::new();
    let group = text(c, "vertex_group_field");
    let size = text(c, "vertex_size_field");
    let fixed = text(c, "plot_mode") == "fixed";
    let unit = text(c, "vertex_extent") == "unit";
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    for (i, r) in t.rows.iter().enumerate() {
        check_step(control, i)?;
        let id = name(&r[text(c, "vertex_id_field")], i)?;
        ensure!(
            seen.insert(id.clone()),
            "顶点表中「{id}」出现多次，请先处理重复编号"
        );
        if !names.contains(id.as_str()) {
            ensure!(
                text(c, "vertex_match") == "allow_extra",
                "顶点「{id}」在网络中没有对应边，请核对编号或选择忽略表中多出的顶点"
            );
            continue;
        }
        let mut a = Attribute {
            row: i,
            ..Default::default()
        };
        if !group.is_empty() {
            a.group = name(&r[group], i)?;
        }
        if !size.is_empty() {
            a.size = Some(
                number(&r[size])
                    .filter(|v| (0.0..=1e100).contains(v))
                    .with_context(|| {
                        format!("顶点「{id}」的「{size}」需要 0 到 1e100 的非负数值")
                    })?,
            );
        }
        if fixed {
            let mut at = [0.; 2];
            for (axis, k) in ["vertex_x_field", "vertex_y_field"].iter().enumerate() {
                let field = text(c, k);
                let n = number(&r[field])
                    .filter(|v| v.abs() <= 1e100)
                    .with_context(|| format!("顶点「{id}」的「{field}」坐标应为有效数字"))?;
                ensure!(
                    !unit || (0.0..=1.).contains(&n),
                    "顶点「{id}」的「{field}」坐标超出 0 到 1"
                );
                low[axis] = low[axis].min(n);
                high[axis] = high[axis].max(n);
                at[axis] = n;
            }
            a.position = Some(at);
        }
        parsed.insert(id, a);
    }
    if let Some(id) = names.iter().find(|id| !parsed.contains_key(**id)) {
        bail!(
            "网络中有 {} 个顶点缺少属性，如「{id}」。请按编号补齐全部顶点",
            names.len() - parsed.len()
        );
    }
    if fixed && !unit {
        // Fit all matched nodes, including those hidden by edge filters.
        // Normalize before scaling so nearly equal large offsets survive.
        let span = (high[0] - low[0]).max(high[1] - low[1]);
        if span == 0. {
            for a in parsed.values_mut() {
                a.position = Some([0.5, 0.5]);
            }
        } else {
            let widths = [(high[0] - low[0]) / span, (high[1] - low[1]) / span];
            let dimension = network::ASPECT;
            let scale = (widths[0] / dimension).max(widths[1]);
            for a in parsed.values_mut() {
                if let Some(at) = &mut a.position {
                    for axis in 0..2 {
                        let side = if axis == 0 { dimension } else { 1. };
                        at[axis] = (0.5
                            + ((at[axis] - low[axis]) / span - widths[axis] / 2.) / scale / side)
                            .clamp(0., 1.);
                    }
                }
            }
        }
    }
    Ok(parsed)
}

impl Build<'_> {
    fn place(&mut self, all: &BTreeSet<&str>, dots: &[Dot], attrs: Option<&Frame>) -> Result<()> {
        let ids = dots
            .iter()
            .flat_map(|d| [d.label.as_str(), d.series.as_str()])
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let mut degree = vec![0usize; ids.len()];
        let mut links = Vec::with_capacity(dots.len());
        let mut scale = Scale {
            edge_peak: 0.,
            size_peak: 0.,
            size_field: String::new(),
            group_field: String::new(),
        };
        for d in dots {
            let i = ids.binary_search(&d.label.as_str()).unwrap();
            let j = ids.binary_search(&d.series.as_str()).unwrap();
            degree[i] += 1;
            degree[j] += 1;
            links.push((i, j));
            scale.edge_peak = scale.edge_peak.max(d.y);
        }
        let parsed = if let Some(t) = attrs {
            let map = read(self.c, t, all, self.control)?;
            scale.size_field = text(self.c, "vertex_size_field").to_owned();
            scale.group_field = text(self.c, "vertex_group_field").to_owned();
            // Store a distinct index for style evidence. Including either
            // endpoint as an edge contribution would expand to its neighbors.
            let proof = dots
                .iter()
                .map(|d| [map[&d.label].row, map[&d.series].row])
                .collect::<Vec<_>>();
            self.details["vertex_rows"] = json!(proof);
            self.details["matched_vertices"] = all.len().into();
            self.details["unused_vertices"] = (t.rows.len() - all.len()).into();
            map
        } else {
            BTreeMap::new()
        };
        let categories = ids
            .iter()
            .filter_map(|id| parsed.get(*id))
            .map(|a| a.group.as_str())
            .filter(|s| !s.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        ensure!(
            categories.len() <= 8,
            "当前范围有 {} 个组，请先缩小到 8 组以内",
            categories.len()
        );
        let positions = if self.spec.mode == "fixed" {
            ids.iter()
                .map(|&id| parsed[id].position.context("缺少顶点坐标"))
                .collect::<Result<Vec<_>>>()?
        } else {
            network::layout(ids.len(), &links, &self.spec)?
        };
        let mut vertices = BTreeMap::new();
        for (i, &id) in ids.iter().enumerate() {
            let position = positions[i];
            let size = parsed
                .get(id)
                .and_then(|a| a.size)
                .unwrap_or(degree[i] as f64);
            scale.size_peak = scale.size_peak.max(size);
            let group = parsed.get(id).map(|a| a.group.clone()).unwrap_or_default();
            let class = categories
                .binary_search(&group.as_str())
                .map_or(0, |k| k + 1);
            vertices.insert(
                id.to_owned(),
                Vertex {
                    position,
                    size,
                    degree: degree[i],
                    group,
                    class,
                },
            );
        }
        let mut overlaps = 0usize;
        for (i, at) in positions.iter().enumerate() {
            for (j, prev) in positions[..i].iter().enumerate() {
                ensure!(
                    at != prev,
                    "顶点「{}」和「{}」的坐标完全重合，请核对坐标或改用其他布局",
                    ids[i],
                    ids[j]
                );
                let dx = (at[0] - prev[0]) * 1020.;
                let dy = (at[1] - prev[1]) * 410.;
                if dx.hypot(dy) < vertices[ids[i]].radius(&scale) + vertices[ids[j]].radius(&scale)
                {
                    overlaps += 1;
                }
            }
        }
        self.details["overlapping_vertices"] = overlaps.into();
        self.details["group_count"] = categories.len().into();
        self.spec.network_scale = Some(scale);
        self.placement = Some(Placement {
            vertices,
            pairs: dots
                .iter()
                .map(|d| (d.label.clone(), d.series.clone()))
                .collect(),
        });
        Ok(())
    }
}
