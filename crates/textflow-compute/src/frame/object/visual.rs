//! Resolve a view against one input snapshot and retain its contributor
//! offsets. Rendering never changes the population or invents missing data.
use super::Operation;
use crate::{
    RunControl,
    frame::{Frame, Origin, check_step, missing, number, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use textflow_files::figure::scene::{Family, Spec, family};
mod aggregate;
mod distribution;
mod heat;
mod network;

/// A pair of measured bounds applies to a single unscaled observation.
/// The editor uses the same rule to decide when the pair is editable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarBounds {
    Enabled,
    RequiresGrouped,
    RequiresAbsolute,
    RequiresSingleValue,
}

impl BarBounds {
    pub fn policy(mode: &str, share: bool, combine: &str) -> Self {
        if mode != "grouped" {
            Self::RequiresGrouped
        } else if share {
            Self::RequiresAbsolute
        } else if combine != "reject" {
            Self::RequiresSingleValue
        } else {
            Self::Enabled
        }
    }
}

fn limit(cfg: &Value, k: &str, lo: usize, hi: usize) -> Result<usize> {
    cfg[k]
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .filter(|&n| (lo..=hi).contains(&n))
        .with_context(|| format!("{k} 需要 {lo} 至 {hi} 之间的整数"))
}
fn fields(ty: Family) -> (&'static [&'static str], &'static [&'static str]) {
    match ty {
        Family::Trend => (&["year_field", "measure_field"], &["series_field"]),
        Family::Scatter => (
            &["x_field", "y_field"],
            &["label_field", "series_field", "size_field"],
        ),
        Family::Heatmap => (&["row_field", "column_field", "measure_field"], &[]),
        Family::Bars => (
            &["label_field", "measure_field"],
            &["series_field", "lower_field", "upper_field"],
        ),
        Family::Distribution => (&["measure_field"], &["series_field"]),
        Family::Flow => (&["from_field", "to_field", "measure_field"], &[]),
        Family::Network => (&[], &[]),
    }
}
pub(super) fn check(op: &Operation, c: &Value, t: &Frame, right: Option<&Frame>) -> Result<()> {
    textflow_files::figure::Publication::from_config(c)?;
    let ty = family(op.out).context("图表输出未登记")?;
    textflow_files::figure::scene::validate_ranges(op.out, c)?;
    let get = |k: &str| text(c, k);
    if op.kind == "curve_chart" {
        for field in [
            "threshold",
            "positive_label",
            "precision",
            "recall",
            "fpr",
            "tpr",
            "roc_auc",
            "average_precision",
        ] {
            t.require(field)?
        }
        ensure!(
            matches!(get("plot_mode"), "roc" | "pr"),
            "请选择 ROC 或 PR 曲线"
        );
        return Ok(());
    }
    let (required, optional) = fields(ty);
    let mut used = HashSet::new();
    for &k in required.iter().chain(optional) {
        let name = get(k);
        if optional.contains(&k) && name.is_empty() {
            continue;
        }
        t.require(name)
            .with_context(|| format!("请检查「{}」的 {} 映射", op.title, k))?;
        ensure!(
            used.insert(name),
            "同一列「{name}」重复承担不同角色，请核对映射"
        );
    }
    ensure!(
        ty == Family::Network
            || matches!(get("plot_missing"), "skip" | "error")
            || ty == Family::Heatmap && get("plot_missing") == "hatch",
        "请选择缺值处理方式"
    );
    let mode = get("plot_mode");
    match ty {
        Family::Trend => {
            ensure!(
                matches!(mode, "line" | "stacked" | "ordered"),
                "请选择趋势图类型"
            );
            ensure!(
                matches!(
                    get("gap_policy"),
                    "break" | "connect" | "zero" | "observed_zero"
                ),
                "请选择缺年口径"
            );
            if mode != "ordered" {
                limit(c, "moving", 1, 30)?;
            }
            ensure!(
                mode != "stacked" || c["y_log"] != true,
                "堆积图要求线性刻度"
            );
        }
        Family::Bars => {
            ensure!(matches!(mode, "grouped" | "stacked"), "请选择条柱类型");
            ensure!(
                get("lower_field").is_empty() == get("upper_field").is_empty(),
                "上下界必须同时提供"
            );
            ensure!(
                get("lower_field").is_empty()
                    || BarBounds::policy(mode, c["share"] == true, get("combine"))
                        == BarBounds::Enabled,
                "误差范围仅用于原值，不能汇总、归一或堆积"
            );
        }
        Family::Heatmap => {
            ensure!(
                matches!(
                    mode,
                    "raw" | "row" | "column" | "standardized" | "correlation"
                ),
                "请选择热图色阶"
            );
            if matches!(mode, "raw" | "standardized") {
                ensure!(
                    matches!(get("heat_domain"), "" | "auto" | "signed" | "positive"),
                    "请选择热图色阶范围"
                );
                ensure!(
                    c["heat_limit"].is_null()
                        || number(&c["heat_limit"]).is_some_and(|v| (0.0..=1e100).contains(&v)),
                    "色阶上限需要填写 0 到 1e100 的有限数值"
                );
            }
            if mode == "standardized" {
                let name = get("measure_field");
                for suffix in ["n", "status", "method"] {
                    t.require(&format!("{name}_{suffix}")).with_context(|| {
                        format!("请用「组内标准化」的结果列制图，并保留 {name}_{suffix}")
                    })?;
                }
            }
            if mode == "correlation" {
                let count = get("pair_count_field");
                t.require(count)
                    .context("请为相关热图指定每对变量的实际配对数列")?;
                ensure!(used.insert(count), "配对数列不能与其他输入重复");
                let method = get("pair_method_field");
                if !method.is_empty() {
                    t.require(method)?;
                    ensure!(used.insert(method), "相关方法列不能与其他输入重复");
                }
                let status = get("pair_status_field");
                if !status.is_empty() {
                    t.require(status)?;
                    ensure!(used.insert(status), "计算情况列不能与其他输入重复");
                }
            }
            if get("plot_missing") == "hatch" || matches!(mode, "correlation" | "standardized") {
                ensure!(
                    get("combine") == "reject",
                    "标准化、相关系数和逐格保留缺值的图都要求每格只有一行，请将重复记录设为停止。"
                );
            }
        }
        Family::Network => {
            network::check(c, right)?;
            limit(c, "edge_limit", 1, 128)?;
            if !get("centre").is_empty() {
                limit(c, "depth", 1, 4)?;
            }
            ensure!(
                number(&c["edge_min"]).is_some_and(|n| n >= 0.),
                "最低边权不可为负"
            );
        }
        Family::Distribution => {
            ensure!(matches!(mode, "histogram" | "box"), "请选择直方图或箱线图");
            if mode == "histogram" {
                limit(c, "bins", 2, 48)?;
            }
        }
        Family::Scatter => {
            limit(c, "point_limit", 2, 4096)?;
        }
        Family::Flow => {
            ensure!(
                get("flow_unit") == "quantity",
                "请确认记录是可加的转移量。相似度、相关系数或秩次不能作为流量。"
            );
            ensure!(
                !matches!(
                    get("measure_field"),
                    "similarity" | "cosine_similarity" | "cosine_distance" | "correlation" | "rank"
                ),
                "相似度、相关系数和名次不能作为流量"
            );
        }
    }
    if matches!(ty, Family::Heatmap | Family::Trend | Family::Bars) {
        ensure!(
            matches!(get("combine"), "sum" | "mean" | "reject" | "max"),
            "请选择相同位置的合并方式"
        );
    }
    if ty == Family::Scatter || ty == Family::Network && mode != "fixed" {
        limit(c, "seed", 0, u32::MAX as usize)?;
    }
    Ok(())
}

#[derive(Default)]
struct Dot {
    label: String,
    series: String,
    x: Option<f64>,
    y: f64,
    lo: Option<f64>,
    hi: Option<f64>,
    weight: Option<f64>,
    raw: Option<f64>,
    src: Vec<usize>,
    missing: bool,
    reason: String,
}
struct Build<'a> {
    ty: Family,
    c: &'a Value,
    spec: Spec,
    placement: Option<network::Placement>,
    control: &'a RunControl,
    missing: Vec<usize>,
    omitted: usize,
    added: usize,
    details: Value,
}
impl Build<'_> {
    fn get(&self, k: &str) -> &str {
        text(self.c, k)
    }
    fn numeric(&self, r: &Value, i: usize, k: &str) -> Result<f64> {
        let field = self.get(k);
        number(&r[field])
            .filter(|v| v.abs() <= 1e90 && (*v == 0. || v.abs() >= 1e-90))
            .with_context(|| format!("第 {} 行的「{field}」需要有限、量级适中的数值", i + 1))
    }
    fn label(&self, r: &Value, i: usize, k: &str) -> Result<String> {
        let field = self.get(k);
        if field.is_empty() {
            return Ok(String::new());
        }
        let label = match &r[field] {
            Value::String(s) => s.trim().to_owned(),
            Value::Number(v) => v.to_string(),
            Value::Bool(v) => v.to_string(),
            _ => bail!("第 {} 行的「{field}」不是有效标签", i + 1),
        };
        ensure!(
            !label.is_empty() && label.chars().count() <= 1024,
            "第 {} 行标签过长或为空",
            i + 1
        );
        Ok(label)
    }
    fn eligible<'a>(&mut self, t: &'a Frame) -> Result<Vec<(usize, &'a Value)>> {
        let (required, optional) = fields(self.ty);
        let keys = required
            .iter()
            .chain(optional)
            .map(|k| self.get(k).to_owned())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let mut items = vec![];
        for (i, r) in t.rows.iter().enumerate() {
            check_step(self.control, i)?;
            if let Some(k) = keys.iter().find(|k| {
                missing(&r[*k])
                    && !(self.ty == Family::Heatmap
                        && self.get("plot_missing") == "hatch"
                        && *k == self.get("measure_field"))
            }) {
                ensure!(
                    self.get("plot_missing") == "skip",
                    "第 {} 行的「{k}」为空，请补齐或明确跳过缺值",
                    i + 1
                );
                self.missing.push(i);
                continue;
            }
            items.push((i, r));
        }
        ensure!(
            !items.is_empty(),
            "{} 行均缺少所选字段的有效值，无法作图",
            self.missing.len()
        );
        Ok(items)
    }
    fn curve(&mut self, t: &Frame) -> Result<Vec<Dot>> {
        let first = t.rows.first().context("无可用阈值")?;
        let roc = self.spec.mode == "roc";
        let pos = first["positive_label"].as_str().context("没有正类标识")?;
        let score = if roc { "roc_auc" } else { "average_precision" };
        let area = number(&first[score]).context("缺少曲线评价值")?;
        let (x, y) = if roc {
            ("fpr", "tpr")
        } else {
            ("recall", "precision")
        };
        self.spec.note = if roc {
            format!("ROC · 曲线下面积 {area:.4} · 同分一起进入，起点为空预测")
        } else {
            format!("PR · 平均精确率 {area:.4} · 阶梯线，不含空预测点")
        };
        let mut out = Vec::new();
        for (i, r) in t.rows.iter().enumerate() {
            check_step(self.control, i)?;
            if !roc && r["precision"].is_null() {
                self.omitted += 1;
                continue;
            }
            let bound = |key: &str| {
                number(&r[key])
                    .filter(|n| (0.0..=1.0).contains(n))
                    .context("分类曲线数值超出有效范围")
            };
            out.push(Dot {
                label: if let Some(v) = r["threshold"].as_f64() {
                    format!("≥ {v:.5}")
                } else {
                    "无预测".into()
                },
                series: format!("正类 · {pos}"),
                x: Some(bound(x)?),
                y: bound(y)?,
                raw: number(&r["threshold"]),
                src: vec![i],
                ..Default::default()
            });
        }
        ensure!(!out.is_empty(), "没有可绘制的阈值");
        self.details["score"] = json!(area);
        self.details["metric"] = json!(score);
        Ok(out)
    }
    fn finish(mut self, op: &Operation, dots: Vec<Dot>) -> Result<Frame> {
        ensure!(!dots.is_empty(), "没有符合条件的记录，请放宽筛选范围");
        ensure!(
            dots.len() <= 4096,
            "图中有 {} 项，超过 4096 项。请先筛选或汇总。",
            dots.len()
        );
        let n = dots
            .iter()
            .map(|d| &d.series)
            .collect::<BTreeSet<_>>()
            .len();
        if matches!(
            self.ty,
            Family::Bars | Family::Distribution | Family::Trend | Family::Scatter
        ) {
            ensure!(n <= 8, "有 {n} 个系列，请先筛选到 8 个以内");
        }
        if !self.missing.is_empty() || self.omitted > 0 {
            self.spec.note.push_str(&format!(
                " · 缺值 {} 行，范围外 {} 行",
                self.missing.len(),
                self.omitted
            ));
        }
        self.spec.checked(op.out)?;
        let mut f = Frame::new(op.labels(), vec![])?;
        for d in dots {
            ensure!(
                !self.spec.x_log || d.x.is_some_and(|v| v > 0.),
                "横轴含非正数，请改用线性刻度"
            );
            ensure!(!self.spec.y_log || d.y > 0., "纵轴含非正数，请改用线性刻度");
            ensure!(
                [d.x, Some(d.y), d.hi, d.lo, d.weight, d.raw]
                    .into_iter()
                    .flatten()
                    .all(|v| v.is_finite() && v.abs() <= 1e100),
                "图表数值超出有效范围"
            );
            let y = (!(self.ty == Family::Heatmap && d.missing)).then_some(d.y);
            let mut row = json!({"label":d.label,"series":d.series,"y":y,"observations":d.src.len(),"view_title":self.spec.title});
            if let Some(pos) = &self.placement {
                pos.write(&mut row, &d)?;
            } else {
                row["x"] = json!(d.x);
                row["lower"] = json!(d.lo);
                row["upper"] = json!(d.hi);
                row["weight"] = json!(d.weight);
                row["raw_value"] = json!(d.raw);
                row["missing"] = d.missing.into();
                row["mark_reason"] = d.reason.into();
                row["series_slot"] = Value::Null;
                row["point_order"] = Value::Null;
            }
            f.push(row, d.src.into_iter().map(|i| Origin(0, i)).collect())?;
        }
        textflow_files::figure::scene::calibrate(&mut self.spec, &mut f.rows, self.c)?;
        let encoded = serde_json::to_string(&self.spec)?;
        ensure!(encoded.len() <= 8192, "图表规格过长，请缩短文字说明");
        for v in &mut f.rows {
            v["view_spec"] = Value::String(encoded.clone());
        }
        f.check()?;
        self.details["spec"] = serde_json::to_value(self.spec)?;
        self.details["excluded_count"] = json!(self.missing.len() + self.omitted);
        self.details["exclusions"] =
            json!({"missing":self.missing.len(),"outside_view":self.omitted});
        self.details["missing_rows"] = json!(
            self.missing
                .iter()
                .take(30)
                .map(|&i| i + 1)
                .collect::<Vec<_>>()
        );
        self.details["imputed"] = json!(self.added);
        self.details["marks"] = json!(f.rows.len());
        f.audit = self.details;
        Ok(f)
    }
}
pub(super) fn run(
    op: &Operation,
    c: &Value,
    t: &Frame,
    right: Option<&Frame>,
    control: &RunControl,
) -> Result<Frame> {
    let get = |k: &str| text(c, k).to_owned();
    let ty = family(op.out).context("未知图表类型")?;
    let mut spec = Spec {
        key: op.out.into(),
        mode: get("plot_mode"),
        gap: get("gap_policy"),
        x_log: ty == Family::Scatter && c["x_log"] == true,
        y_log: matches!(ty, Family::Trend | Family::Scatter) && c["y_log"] == true,
        seed: if text(c, "plot_mode") == "fixed" {
            0
        } else {
            c["seed"].as_u64().unwrap_or_default() as u32
        },
        ..Default::default()
    };
    presentation(&mut spec, op, c)?;
    let mut b = Build {
        ty,
        c,
        spec,
        placement: None,
        control,
        missing: vec![],
        omitted: 0,
        added: 0,
        details: json!({}),
    };
    if op.kind == "curve_chart" {
        let dots = b.curve(t)?;
        return b.finish(op, dots);
    }
    let eligible = b.eligible(t)?;
    let dots = match ty {
        Family::Network => b.network(&eligible, right)?,
        Family::Distribution => b.distribution(&eligible)?,
        Family::Scatter => b.scatter(&eligible)?,
        _ => b.aggregate(&eligible)?,
    };
    b.finish(op, dots)
}

fn presentation(spec: &mut Spec, op: &Operation, c: &Value) -> Result<()> {
    let ty = family(op.out).context("未知图表类型")?;
    let get = |k: &str| text(c, k).to_owned();
    let axis = |caption: &str, default: &str| {
        if text(c, caption).is_empty() {
            match text(c, default) {
                "year" => "年份",
                "tf" => "出现次数",
                "df" => "覆盖篇数",
                "term" => "词项",
                "tf_in_year" => "当年出现次数",
                "df_in_year" => "当年覆盖篇数",
                "x" => "横坐标",
                "y" => "纵坐标",
                "cluster_id" => "组号",
                "group_id" => "分组",
                "source" => "起点",
                "target" => "终点",
                field => field,
            }
            .to_owned()
        } else {
            get(caption)
        }
    };
    let (x, y) = match ty {
        Family::Trend => ("year_field", "measure_field"),
        Family::Scatter => ("x_field", "y_field"),
        Family::Bars => ("label_field", "measure_field"),
        Family::Heatmap => ("column_field", "row_field"),
        Family::Distribution => ("measure_field", "measure_field"),
        Family::Network => ("", ""),
        Family::Flow => ("from_field", "to_field"),
    };
    spec.x_caption = axis("x_caption", x);
    spec.y_caption = axis("y_caption", y);
    if op.kind == "curve_chart" {
        let roc = spec.mode == "roc";
        spec.x_caption = if roc { "假阳性率" } else { "召回率" }.into();
        spec.y_caption = if roc { "真阳性率" } else { "精确率" }.into();
    } else if ty == Family::Distribution {
        if spec.mode == "box" {
            if text(c, "x_caption").is_empty() {
                spec.x_caption = get("series_field");
            }
        } else if text(c, "y_caption").is_empty() {
            spec.y_caption = "记录数".into();
        }
    }
    spec.publication = textflow_files::figure::Publication::from_config(c)?;
    let title = text(c, "view_title");
    spec.title = if title.is_empty() { op.title } else { title }.into();
    spec.palette = text(c, "palette").into();
    spec.labels = c["plot_labels"] == true;
    spec.grid = c["grid_lines"] != false;
    Ok(())
}
/// Materialize a new view from a previously verified mark table. Leave all
/// data-bearing fields, the full-axis domain and every row's provenance intact.
pub fn repaint(kind: &str, c: &Value, frame: &mut Frame, control: &RunControl) -> Result<bool> {
    let op = super::operation(kind)
        .filter(|op| op.role == "Figure")
        .context("没有图表定义")?;
    let mut spec: Spec =
        serde_json::from_value(frame.audit["spec"].clone()).context("图表检查点没有完整规格")?;
    presentation(&mut spec, op, c)?;
    textflow_files::figure::scene::calibrate(&mut spec, &mut frame.rows, c)?;
    spec.checked(op.out)?;
    let display = serde_json::to_value(&spec)?;
    if frame.audit["spec"] == display {
        return Ok(false);
    }
    let wire = Value::String(serde_json::to_string(&spec)?);
    for (i, row) in frame.rows.iter_mut().enumerate() {
        check_step(control, i)?;
        row["view_spec"] = wire.clone();
        row["view_title"] = spec.title.clone().into();
    }
    frame.audit["spec"] = display;
    frame.check()?;
    Ok(true)
}
#[cfg(test)]
mod tests;
