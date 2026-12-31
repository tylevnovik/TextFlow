//! Geometry and visual scales are computed once, then saved with each
//! displayed edge. Filtering retains the layout without copying hidden points.
use super::*;
use std::f64::consts::TAU;
pub const ASPECT: f64 = 1020. / 410.;
/// Deterministic, small force layout. Never change the graph used by a
/// centrality, community or backbone calculation to improve the drawing.
pub fn layout(n: usize, links: &[(usize, usize)], spec: &Spec) -> Result<Vec<[f64; 2]>> {
    ensure!(
        (1..=36).contains(&n) && links.len() <= 128 && links.iter().all(|&(i, j)| i < n && j < n),
        "网络布局的顶点或边超出范围"
    );
    ensure!(
        matches!(spec.mode.as_str(), "circle" | "force"),
        "选择环形或力导向布局"
    );
    if n == 1 {
        return Ok(vec![[0.5, 0.5]]);
    }
    Ok(solve(n, links, spec)
        .into_iter()
        .map(|(x, y)| [(x - 90.) / 1020., (600. - y) / 410.])
        .collect())
}

fn solve(n: usize, links: &[(usize, usize)], s: &Spec) -> Vec<(f64, f64)> {
    let mut p = (0..n)
        .map(|i| {
            let angle = TAU * (i as f64 / n as f64 + (s.seed % 1000) as f64 / 1000.);
            (600. + angle.cos() * 413., 395. + angle.sin() * 201.)
        })
        .collect::<Vec<_>>();
    if s.mode == "circle" {
        return p;
    }
    for tick in 0..140 {
        let mut force = vec![(0_f64, 0_f64); n];
        for i in 0..n {
            for j in 0..i {
                let x = p[i].0 - p[j].0;
                let y = p[i].1 - p[j].1;
                let d = (x * x + y * y).max(0.25);
                let k = 3600. / d;
                force[i].0 += k * x;
                force[i].1 += k * y;
                force[j].0 -= k * x;
                force[j].1 -= k * y;
            }
        }
        for &(i, j) in links {
            let x = p[i].0 - p[j].0;
            let y = p[i].1 - p[j].1;
            let k = (x.hypot(y) - 130.).max(0.) * 0.0009;
            force[i].0 -= k * x;
            force[i].1 -= k * y;
            force[j].0 += k * x;
            force[j].1 += k * y;
        }
        let temp = 21. * (1. - tick as f64 / 141.);
        for (v, (dx, dy)) in p.iter_mut().zip(force) {
            let dx = dx + (600. - v.0) * 0.11;
            let dy = dy + (390. - v.1) * 0.21;
            let k = (temp / dx.hypot(dy).max(0.001)).min(0.85);
            v.0 += dx * k;
            v.1 += dy * k;
        }
    }
    // Fit once, after the simulation. Clamping on every iteration used
    // to align disconnected components along the lower boundary.
    for axis in [false, true] {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for &(x, y) in &p {
            let v = if axis { x } else { y };
            lo = lo.min(v);
            hi = hi.max(v);
        }
        for (x, y) in &mut p {
            let (v, centre, span) = if axis {
                (x, 600., 961.)
            } else {
                (y, 395., 384.)
            };
            *v = centre + (*v - (hi + lo) / 2.) * (span / (hi - lo).max(span * 0.68));
        }
    }
    p
}

pub const FIELDS: &[&str] = &[
    "label",
    "series",
    "y",
    "observations",
    "source_group",
    "target_group",
    "source_class",
    "target_class",
    "source_value",
    "target_value",
    "source_x",
    "source_y",
    "target_x",
    "target_y",
    "source_degree",
    "target_degree",
    "reciprocal",
    "view_title",
    "view_spec",
];
pub(super) const TABLE: &[(&str, &str)] = &[
    ("label", "起点"),
    ("series", "终点"),
    ("y", "边权"),
    ("source_group", "起点组别"),
    ("target_group", "终点组别"),
    ("source_value", "起点大小依据"),
    ("target_value", "终点大小依据"),
    ("source_degree", "原图起点度数"),
    ("target_degree", "原图终点度数"),
    ("source_x", "起点横坐标"),
    ("source_y", "起点纵坐标"),
    ("target_x", "终点横坐标"),
    ("target_y", "终点纵坐标"),
    ("observations", "来源行数"),
];
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scale {
    pub edge_peak: f64,
    pub size_peak: f64,
    pub group_field: String,
    pub size_field: String,
}
impl Scale {
    pub(super) fn check(&self) -> Result<()> {
        ensure!(
            self.edge_peak > 0.
                && self.edge_peak <= 1e100
                && self.size_peak >= 0.
                && self.size_peak <= 1e100
                && self.group_field.len() <= 1024
                && self.size_field.len() <= 1024,
            "网络图的边权或大小范围有误"
        );
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Vertex {
    pub position: [f64; 2],
    pub degree: usize,
    pub size: f64,
    pub group: String,
    /// One-based color key on the original display, zero if ungrouped.
    pub class: usize,
}
impl Vertex {
    pub fn write(&self, edge: &mut Value, side: &str) {
        for (key, n) in [
            ("x", self.position[0]),
            ("y", self.position[1]),
            ("value", self.size),
        ] {
            edge[format!("{side}_{key}")] = n.into();
        }
        edge[format!("{side}_degree")] = self.degree.into();
        edge[format!("{side}_group")] = self.group.clone().into();
        edge[format!("{side}_class")] = self.class.into();
    }
    pub(super) fn read(edge: &Value, side: &str, scale: &Scale) -> Result<Self> {
        let get = |k: &str| &edge[format!("{side}_{k}")];
        let num = |k: &str| max_num(get(k));
        let integer = |k: &str| {
            get(k)
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .context("网络的组别编号或度数有误")
        };
        let v = Self {
            position: [num("x")?, num("y")?],
            degree: integer("degree")?,
            size: num("value")?,
            group: get("group").as_str().context("节点组名无效")?.to_owned(),
            class: integer("class")?,
        };
        ensure!(
            v.position.iter().all(|n| (0.0..=1.).contains(n))
                && v.size <= scale.size_peak
                && (1..=256).contains(&v.degree)
                && (scale
                    .size_field
                    .is_empty()
                    .then_some(v.degree as f64)
                    .is_none_or(|d| d == v.size)),
            "网络图坐标、度数或大小不在原图范围内"
        );
        ensure!(
            if scale.group_field.is_empty() {
                v.class == 0 && v.group.is_empty()
            } else {
                (1..=8).contains(&v.class) && !v.group.is_empty() && v.group.len() <= 1024
            },
            "网络图顶点组别与色标不符"
        );
        Ok(v)
    }
    pub(super) fn at(&self) -> (f64, f64) {
        (
            90. + 1020. * self.position[0],
            600. - 410. * self.position[1],
        )
    }
    pub fn radius(&self, scale: &Scale) -> f64 {
        if scale.size_peak == 0. {
            9.
        } else {
            (81. + 319. * (self.size / scale.size_peak)).sqrt()
        }
    }
}
fn max_num(v: &Value) -> Result<f64> {
    v.as_f64()
        .filter(|n| *n >= 0. && n.is_finite())
        .context("网络图需要非负有限数值")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layouts_are_bounded_repeatable_and_keep_disconnected_components_off_the_frame() -> Result<()>
    {
        let mut s = Spec {
            mode: "force".into(),
            seed: 73,
            ..Default::default()
        };
        for n in [1, 2, 8, 15, 36] {
            let edges = (1..n)
                .filter(|&i| i % 3 != 0)
                .map(|i| (i - 1, i))
                .collect::<Vec<_>>();
            for mode in ["circle", "force"] {
                s.mode = mode.into();
                let out = layout(n, &edges, &s)?;
                assert_eq!(out, layout(n, &edges, &s)?);
                assert_eq!(out.len(), n);
                assert!(out.iter().flatten().all(|&v| v > 0. && v < 1.));
                for (i, p) in out.iter().enumerate() {
                    assert!(!out[..i].contains(p));
                }
            }
        }
        assert!(layout(4, &[(0, 4)], &s).is_err());
        assert!(layout(37, &[], &s).is_err());
        Ok(())
    }
}
