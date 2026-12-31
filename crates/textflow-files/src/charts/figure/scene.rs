//! A data-bound figure is a bounded table of marks. File, GPUI and current
//! view exports all consume the same marks. No arbitrary markup is accepted.
use super::{Mark, Preview};
use crate::charts::{self, Chart, clip, escape};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Family {
    Trend,
    Scatter,
    Heatmap,
    Bars,
    Distribution,
    Network,
    Flow,
}
pub fn family(key: &str) -> Option<Family> {
    Some(match key {
        "trend_plot" | "curve_plot" => Family::Trend,
        "scatter_plot" => Family::Scatter,
        "heatmap_plot" => Family::Heatmap,
        "value_plot" => Family::Bars,
        "distribution_plot" => Family::Distribution,
        "network_plot" => Family::Network,
        "flow_plot" => Family::Flow,
        _ => return None,
    })
}
pub(crate) fn is_mapped(base: &str) -> bool {
    matches!(base, "term_cloud" | "term_ranking") || family(base).is_some()
}
pub fn fields(key: &str) -> &'static [&'static str] {
    if family(key) == Some(Family::Network) {
        network::FIELDS
    } else {
        FIELDS
    }
}
pub const FIELDS: &[&str] = &[
    "label",
    "series",
    "x",
    "y",
    "lower",
    "upper",
    "weight",
    "observations",
    "raw_value",
    "missing",
    "mark_reason",
    "series_slot",
    "point_order",
    "view_title",
    "view_spec",
];
/// The compact grid and report use the same field order. Keep the wire names
/// and the complete spec in the machine-readable table.
pub fn table_fields(key: &str, spec: &Value) -> &'static [(&'static str, &'static str)] {
    let (key, _) = crate::split_result_key(key, |base| {
        is_mapped(base) || matches!(base, "correlation_table" | "report_panels")
    });
    if matches!(key, "term_cloud" | "term_ranking") {
        if spec
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .is_some_and(|v| v["grouped"] == true)
        {
            return &[
                ("term", "词项"),
                ("weight", "权重"),
                ("term_group", "类别"),
                ("group_order", "类别序号"),
                ("source_count", "合并行数"),
                ("first_row", "首个来源行"),
                ("layout_status", "原图排版"),
                ("view_title", "图名"),
            ];
        }
        return &[
            ("term", "词项"),
            ("weight", "权重"),
            ("source_count", "合并行数"),
            ("first_row", "首个来源行"),
            ("layout_status", "原图排版"),
            ("view_title", "图名"),
        ];
    }
    if key == "correlation_table" {
        return &[
            ("row_variable", "行变量"),
            ("column_variable", "列变量"),
            ("coefficient", "相关系数"),
            ("paired_n", "配对数"),
            ("excluded_n", "排除数"),
            ("pair_status", "计算情况"),
            ("correlation_method", "方法"),
            ("pair_missing", "缺值规则"),
            ("minimum_pairs", "最低配对数"),
        ];
    }
    if key == "report_panels" {
        return &[
            ("panel", "位置"),
            ("panel_title", "图名"),
            ("caption", "图注"),
            ("method", "统计口径"),
            ("source_rows", "行数"),
            ("scope", "来源"),
            ("source_key", "结果表"),
            ("source_sha256", "内容摘要"),
            ("section", "小节"),
            ("section_note", "本节说明"),
            ("layout_columns", "每行图数"),
        ];
    }
    let Some(ty) = family(key) else {
        return &[];
    };
    let Some(spec) = spec
        .as_str()
        .and_then(|s| serde_json::from_str::<Spec>(s).ok())
        .filter(|s| s.key == key)
    else {
        return &[];
    };
    match (ty, spec.mode.as_str()) {
        (Family::Trend, "stacked") => &[
            ("label", "年份"),
            ("series", "系列"),
            ("weight", "本系列"),
            ("y", "累计值"),
            ("raw_value", "当年原值"),
            ("observations", "来源行数"),
            ("missing", "补零"),
            ("mark_reason", "补零依据"),
        ],
        (Family::Trend, "roc") => &[
            ("raw_value", "阈值"),
            ("x", "假阳性率"),
            ("y", "真阳性率"),
            ("series", "正类"),
        ],
        (Family::Trend, "pr") => &[
            ("raw_value", "阈值"),
            ("x", "召回率"),
            ("y", "精确率"),
            ("series", "正类"),
        ],
        (Family::Trend, "ordered") => &[
            ("x", "横轴"),
            ("y", "纵轴"),
            ("series", "系列"),
            ("observations", "来源行数"),
        ],
        (Family::Trend, _) => &[
            ("label", "年份"),
            ("series", "系列"),
            ("y", "图中值"),
            ("raw_value", "当年原值"),
            ("observations", "来源行数"),
            ("missing", "补零"),
            ("mark_reason", "补零依据"),
        ],
        (Family::Heatmap, "correlation") => &[
            ("series", "行变量"),
            ("label", "列变量"),
            ("y", "相关系数"),
            ("weight", "配对数"),
            ("mark_reason", "计算情况"),
        ],
        (Family::Heatmap, "standardized") => &[
            ("series", "行"),
            ("label", "列"),
            ("y", "换算值"),
            ("weight", "组内有效行数"),
            ("mark_reason", "计算情况"),
        ],
        (Family::Heatmap, _) => &[
            ("series", "行"),
            ("label", "列"),
            ("y", "图中值"),
            ("observations", "来源行数"),
            ("raw_value", "换算前"),
        ],
        (Family::Flow, _) => &[
            ("label", "起点"),
            ("series", "终点"),
            ("y", "流量"),
            ("observations", "来源行数"),
        ],
        (Family::Network, _) => network::TABLE,
        (Family::Distribution, "box") => &[
            ("label", "分组"),
            ("y", "中位数"),
            ("observations", "样本量"),
            ("lower", "下四分位"),
            ("upper", "上四分位"),
            ("x", "下须"),
            ("raw_value", "上须"),
            ("weight", "离群数"),
        ],
        (Family::Distribution, _) => &[
            ("lower", "左边界"),
            ("upper", "右边界"),
            ("y", "记录数"),
            ("series", "分组"),
            ("label", "区间中点"),
        ],
        (Family::Scatter, _) => &[
            ("label", "标识"),
            ("x", "横轴"),
            ("y", "纵轴"),
            ("series", "分组"),
            ("weight", "点大小"),
        ],
        (Family::Bars, "stacked") => &[
            ("label", "类别"),
            ("series", "系列"),
            ("weight", "本系列"),
            ("y", "累计值"),
            ("observations", "来源行数"),
            ("raw_value", "换算前"),
        ],
        (Family::Bars, _) => &[
            ("label", "类别"),
            ("y", "图中值"),
            ("series", "系列"),
            ("observations", "来源行数"),
            ("lower", "下界"),
            ("upper", "上界"),
            ("raw_value", "换算前"),
        ],
    }
}
/// A redundant copy on each row lets a reordered/subset table stand alone.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Spec {
    pub publication: super::Publication,
    pub key: String,
    pub title: String,
    pub palette: String,
    pub x_caption: String,
    pub y_caption: String,
    pub mode: String,
    pub x_log: bool,
    pub y_log: bool,
    pub labels: bool,
    pub grid: bool,
    pub seed: u32,
    pub directed: bool,
    pub note: String,
    pub gap: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heat_limit: Option<f64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub heat_signed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_scale: Option<network::Scale>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coordinates: Option<Coordinates>,
}
impl Spec {
    pub fn checked(&self, key: &str) -> Result<Family> {
        self.publication.check()?;
        let ty = family(key).context("未知的可视化类型")?;
        ensure!(
            key == self.key
                && ["ocean", "earth", "ink", "contrast"].contains(&self.palette.as_str()),
            "图表类型或配色无效"
        );
        ensure!(
            !self.title.trim().is_empty()
                && self.title.chars().count() <= 120
                && self.note.chars().count() <= 256
                && self.x_caption.chars().count() <= 80
                && self.y_caption.chars().count() <= 80,
            "请核对图名、坐标轴及附注长度"
        );
        ensure!(!self.x_log || ty == Family::Scatter, "此横轴不支持对数刻度");
        ensure!(
            !self.y_log || matches!(ty, Family::Scatter | Family::Trend),
            "此纵轴不支持对数刻度"
        );
        if let Some(v) = self.heat_limit {
            ensure!(
                ty == Family::Heatmap && (0.0..=1e100).contains(&v),
                "热图色阶上限无效"
            );
        }
        if ty == Family::Network {
            self.network_scale
                .as_ref()
                .context("缺失网络图的原始范围")?
                .check()?;
        } else {
            ensure!(self.network_scale.is_none(), "其他图表不能使用网络图范围");
        }
        if let Some(domain) = self.coordinates {
            domain.check(self, ty)?;
        }
        Ok(ty)
    }
}
#[derive(Clone, Debug)]
struct Datum {
    row: usize,
    label: String,
    series: String,
    slot: Option<usize>,
    order: Option<usize>,
    x: Option<f64>,
    y: Option<f64>,
    lo: Option<f64>,
    hi: Option<f64>,
    weight: Option<f64>,
    raw: Option<f64>,
    n: usize,
    missing: bool,
    reason: String,
}
impl Datum {
    fn compare(&self, other: &Self, curve: bool) -> std::cmp::Ordering {
        if curve {
            other
                .raw
                .unwrap_or(f64::INFINITY)
                .total_cmp(&self.raw.unwrap_or(f64::INFINITY))
        } else {
            self.x
                .partial_cmp(&other.x)
                .unwrap_or(std::cmp::Ordering::Equal)
        }
    }
    fn read(row: usize, v: &Value) -> Result<Self> {
        let numeric = |key: &str| -> Result<Option<f64>> {
            if v[key].is_null() {
                return Ok(None);
            }
            let n = v[key]
                .as_f64()
                .filter(|x| x.is_finite() && x.abs() <= 1.0e100)
                .with_context(|| format!("第 {} 行的 {key} 需要有限数值", row + 1))?;
            Ok(Some(n))
        };
        let name = |key: &str| v[key].as_str().unwrap_or_default().to_owned();
        Ok(Self {
            row,
            label: name("label"),
            series: name("series"),
            order: if v["point_order"].is_null() {
                None
            } else {
                Some(
                    v["point_order"]
                        .as_u64()
                        .filter(|&x| x < 4096)
                        .context("点的系列内次序无效")? as usize,
                )
            },
            slot: if v["series_slot"].is_null() {
                None
            } else {
                Some(
                    v["series_slot"]
                        .as_u64()
                        .filter(|&x| x < 8)
                        .context("系列编号须为 0 到 7")? as usize,
                )
            },
            x: numeric("x")?,
            y: numeric("y")?,
            weight: numeric("weight")?,
            lo: numeric("lower")?,
            hi: numeric("upper")?,
            raw: numeric("raw_value")?,
            n: v["observations"].as_u64().unwrap_or_default() as usize,
            missing: v["missing"] == true,
            reason: name("mark_reason"),
        })
    }
    fn x(&self) -> Result<f64> {
        self.x.context("缺少横坐标")
    }
    fn y(&self) -> Result<f64> {
        self.y.context("缺少数值")
    }
}
const LEFT: f64 = 146.;
const RIGHT: f64 = 1134.;
const TOP: f64 = 204.;
const BOTTOM: f64 = 574.;
const W: f64 = RIGHT - LEFT;
const H: f64 = BOTTOM - TOP;
fn short(s: &str, n: usize) -> String {
    escape(&clip(s, n))
}
fn num(n: f64) -> String {
    if n == 0. {
        return "0".into();
    }
    if n.abs() >= 1e6 || n.abs() < 0.001 {
        return format!("{n:.2e}");
    }
    let precision = if n.abs() < 0.1 {
        5
    } else if n.abs() < 10. {
        3
    } else {
        2
    };
    format!("{n:.precision$}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}
struct Canvas<'a> {
    svg: String,
    marks: Vec<Mark>,
    spec: &'a Spec,
}
impl Canvas<'_> {
    fn color(&self, i: usize) -> &'static str {
        let palette: &[&str] = match self.spec.palette.as_str() {
            "earth" => &[
                "#a44027", "#347460", "#825b24", "#965e81", "#646f2e", "#c98515", "#7d4651",
                "#246576",
            ],
            "ink" => &[
                "#102f50", "#3d6180", "#64768d", "#183e66", "#586782", "#3e515e", "#475c8a",
                "#1e5360",
            ],
            "contrast" => &[
                "#005d99", "#bd5215", "#007a5b", "#9c4680", "#6e5312", "#295fc5", "#a13737",
                "#3b6a20",
            ],
            _ => &[
                "#1662b3", "#098477", "#704cba", "#c26315", "#bc405d", "#1978a1", "#5e7d21",
                "#985781",
            ],
        };
        palette[i % palette.len()]
    }
    fn hit(&mut self, row: usize, x: f64, y: f64, w: f64, h: f64) {
        if ![x, y, w, h].into_iter().all(f64::is_finite) {
            return;
        }
        let (l, t, r, b) = (x.max(0.), y.max(0.), (x + w).min(1200.), (y + h).min(740.));
        if r > l && b > t {
            self.marks.push(Mark {
                row,
                x: l as f32,
                y: t as f32,
                w: (r - l) as f32,
                h: (b - t) as f32,
            });
        }
    }
    fn text(&mut self, x: f64, y: f64, size: u32, anchor: &str, txt: &str, cap: usize) {
        let size = self.spec.publication.size(size);
        let cap = self.spec.publication.cap(cap);
        let _ = write!(
            self.svg,
            r##"<text x="{x:.2}" y="{y:.2}" font-size="{size}" text-anchor="{anchor}">{}</text>"##,
            short(txt, cap)
        );
    }
    fn legend(&mut self, groups: &[String], slots: &[usize]) {
        if !self.spec.publication.show_legend
            || groups.is_empty()
            || (groups.len() == 1 && groups[0].is_empty())
        {
            return;
        }
        let dx = (1070. / groups.len() as f64).min(252.);
        for (i, g) in groups.iter().enumerate() {
            let x = 56. + i as f64 * dx;
            let slot = slots[i];
            let color = self.color(slot);
            symbol(&mut self.svg, slot, x + 8., 153., 8., color, &escape(g));
            self.text(
                x + 25.,
                160.,
                19,
                "start",
                g,
                ((dx - 33.) / 19.).floor().max(3.) as usize,
            );
        }
    }
}
fn values(data: &[Datum], field: impl Fn(&Datum) -> &String) -> Vec<String> {
    data.iter()
        .map(field)
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}
fn symbol(svg: &mut String, group: usize, x: f64, y: f64, r: f64, color: &str, title: &str) {
    let _ = write!(
        svg,
        r##"<g fill="{color}" stroke="white" stroke-width="1.4" transform="translate({x:.2},{y:.2})"><title>{title}</title>"##
    );
    let d = 2. * r;
    match group % 4 {
        0 => {
            let _ = write!(svg, r#"<circle r="{r:.2}"/>"#);
        }
        1 => {
            let _ = write!(
                svg,
                r#"<rect x="-{r:.2}" y="-{r:.2}" width="{d:.2}" height="{d:.2}" rx="1"/>"#
            );
        }
        2 => {
            let _ = write!(
                svg,
                r#"<path d="M0 -{r:.2} L{r:.2} 0 L0 {r:.2} L-{r:.2} 0Z"/>"#
            );
        }
        _ => {
            let _ = write!(
                svg,
                r#"<path d="M0 -{r:.2} L{r:.2} {r:.2} L-{r:.2} {r:.2}Z"/>"#
            );
        }
    }
    svg.push_str("</g>");
}

mod alignment;
mod axes;
pub use alignment::{Alignment, Link};
mod coordinates;
pub use coordinates::{Coordinates, calibrate, validate_ranges};
mod graph;
mod grid;
pub mod network;
pub(in crate::charts) fn draw(key: &str, rows: &[Value]) -> Result<(Chart, Vec<Mark>)> {
    let (key, _) = crate::split_result_key(key, is_mapped);
    if matches!(key, "term_cloud" | "term_ranking") {
        return super::term_chart(key, rows);
    }
    let (spec, kind, data) = decode(key, rows)?;
    render(&spec, kind, &data, rows)
}

pub(crate) struct PanelData {
    spec: Spec,
    kind: Family,
    data: Vec<Datum>,
    digest: [u8; 32],
}
impl PanelData {
    pub(crate) fn check(&self, count: usize, expected: &str) -> Result<()> {
        ensure!(
            self.data.len() == count,
            "共用刻度只适用于完整图表。请检查选集"
        );
        let mut hex = String::with_capacity(64);
        for b in self.digest {
            write!(hex, "{b:02x}")?;
        }
        ensure!(hex == expected, "面板与归档内容不一致，无法共用坐标或图例");
        Ok(())
    }
}

pub(in crate::charts) fn for_report(
    key: &str,
    rows: &[Value],
    digest: Option<[u8; 32]>,
) -> Result<Chart> {
    let (spec, kind, data) = decode(key, rows)?;
    let (mut chart, _) = render(&spec, kind, &data, rows)?;
    if let Some(digest) = digest
        && spec.coordinates.is_some()
        && key != "curve_plot"
    {
        chart.axis_data = Some(std::sync::Arc::new(PanelData {
            spec,
            kind,
            data,
            digest,
        }));
    }
    Ok(chart)
}

fn decode(key: &str, rows: &[Value]) -> Result<(Spec, Family, Vec<Datum>)> {
    ensure!(
        !rows.is_empty() && rows.len() <= 4096,
        "图表需要 1 至 4096 条标记"
    );
    let raw = rows[0]["view_spec"].as_str().context("缺少图表规格")?;
    ensure!(
        raw.len() <= 8192 && rows.iter().all(|r| r["view_spec"] == raw),
        "图表中的规格不一致"
    );
    let spec: Spec = serde_json::from_str(raw)?;
    let kind = spec.checked(key)?;
    let data = rows
        .iter()
        .enumerate()
        .map(|(i, v)| Datum::read(i, v))
        .collect::<Result<Vec<_>>>()?;
    Ok((spec, kind, data))
}

fn render(spec: &Spec, kind: Family, data: &[Datum], rows: &[Value]) -> Result<(Chart, Vec<Mark>)> {
    let key = &spec.key;
    let mut c = Canvas {
        svg: String::new(),
        marks: vec![],
        spec,
    };
    match kind {
        Family::Trend | Family::Scatter => axes::points(&mut c, kind, data)?,
        Family::Bars | Family::Distribution => axes::bars(&mut c, kind, data)?,
        Family::Heatmap => grid::heat(&mut c, data)?,
        Family::Network => graph::network(&mut c, data, rows)?,
        Family::Flow => graph::flow(&mut c, data)?,
    }
    ensure!(!c.marks.is_empty(), "没有可显示的记录");
    c.text(
        1150.,
        710.,
        18,
        "end",
        &spec.note,
        if spec.publication.show_brand { 43 } else { 57 },
    );
    let title = short(&spec.title, spec.publication.cap(18));
    let mut subtitle = format!(
        "{} 项{}",
        c.marks.len(),
        if spec.x_log || spec.y_log {
            " · 对数刻度"
        } else {
            ""
        }
    );
    if let Some(domain) = spec.coordinates
        && data.len() < domain.marks
    {
        let _ = write!(subtitle, " · 原图 {} 项", domain.marks);
        if key == "curve_plot" {
            subtitle.push_str(" · 评价值按原图计算");
        }
    }
    if kind == Family::Heatmap && matches!(spec.mode.as_str(), "correlation" | "standardized") {
        // Compute the range again for the active view. After filtering it
        // may be narrower than the range in the archived table.
        let mut counts = data.iter().filter_map(|d| d.weight.map(|n| n as u64));
        if let Some(first) = counts.next() {
            let (lo, hi) = counts.fold((first, first), |(a, b), n| (a.min(n), b.max(n)));
            let _ = write!(subtitle, " · n={lo}");
            if lo != hi {
                let _ = write!(subtitle, "–{hi}");
            }
        }
    }
    let chart = Chart {
        key: key.clone(),
        html_svg: None,
        axis_data: None,
        page: None,
        width_mm: spec.publication.figure_width_mm,
        svg: spec.publication.frame(&title, &subtitle, &c.svg),
    };
    Ok((chart, c.marks))
}
pub fn preview(key: &str, rows: &[Value]) -> Result<Preview> {
    let (chart, marks) = draw(key, rows)?;
    let mut png = Vec::new();
    charts::preview_png(&chart, &mut png)?;
    Ok(Preview { png, marks })
}
