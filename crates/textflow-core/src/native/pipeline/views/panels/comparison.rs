//! Validate the meaning of a comparison before fitting any common scale.
//! Captions, identical column names or compatible numeric types alone do
//! not make two estimates comparable.
use super::*;
use textflow_files::figure::scene::{Alignment, Link};

pub(super) struct Settings {
    pub axes: Link,
    pub legend: bool,
    pub basis: String,
}
impl Settings {
    pub fn read(c: &Value) -> Result<Self> {
        let axes: Link =
            serde_json::from_value(c["panel_axes"].clone()).context("请选择要共用的坐标轴")?;
        let legend = c["common_legend"].as_bool().context("请选择是否共用图例")?;
        let basis = if axes != Link::Independent || legend {
            field(c, "comparison_basis").trim().to_owned()
        } else {
            String::new()
        };
        ensure!(basis.chars().count() <= 400, "比较依据最多 400 字");
        Ok(Self {
            axes,
            legend,
            basis,
        })
    }
    pub fn calibration(&self, plan: &Plan, node: &Node) -> Result<Alignment> {
        let link = self.axes;
        let alignment = Alignment::new(link, self.legend);
        if !alignment.enabled() {
            return Ok(alignment);
        }
        let sources = plan.inputs(node).map(|(n, _, _)| n).collect::<Vec<_>>();
        ensure!(sources.len() >= 2, "共用坐标或图例需要至少两张图表");
        let head = sources[0];
        let kind = head.node_type.as_str();
        let points = matches!(kind, "trend_chart" | "scatter_chart");
        ensure!(
            points || matches!(kind, "value_chart" | "distribution_chart"),
            "共用坐标或图例需要同类的趋势、散点、条柱或分布图。请改选各图独立"
        );
        ensure!(!link.x() || points, "只有趋势图或散点图可共用横轴");
        ensure!(
            sources.iter().all(|n| n.node_type == kind),
            "图表类型不同，请分成多个小节或改选各图独立"
        );
        let config = &head.config;
        let same = |keys: &[&str], what: &str| -> Result<()> {
            ensure!(
                sources
                    .iter()
                    .all(|n| keys.iter().all(|&k| n.config[k] == config[k])),
                "{what}不一致。请逐图核对，或改为各图独立"
            );
            Ok(())
        };
        same(&["plot_mode"], "图表绘制方式")?;
        let wires = sources
            .iter()
            .map(|s| {
                let (n, port) = plan
                    .producer_of(s, "table_in")
                    .context("请先接入绘图数据")?;
                Ok((n.node_id.as_str(), port))
            })
            .collect::<Result<HashSet<_>>>()?;
        ensure!(
            wires.len() == 1 || !self.basis.is_empty(),
            "图表使用不同的输入表。请在「比较依据」说明可比的单位、坐标系或类别含义，再共用坐标或图例"
        );
        let check = |k: &str, name: &str| -> Result<()> {
            same(&[k], name)?;
            let key = field(config, k);
            if key.is_empty() || wires.len() == 1 {
                return Ok(());
            }
            let mut known: Option<textflow_files::metrics::Metric> = None;
            for n in &sources {
                let info = crate::views::input_schema(&plan.graph, &n.node_id, 0, |id| {
                    plan.history_headers.get(id).cloned().unwrap_or_default()
                });
                if let Some(&metric) = info.measures.get(key) {
                    if let Some(previous) = known {
                        ensure!(
                            metric == previous,
                            "{name}「{key}」的统计口径不同（{}、{}），不能共用。请确认指标与单位",
                            metric.meaning().label,
                            previous.meaning().label
                        );
                    }
                    known = Some(metric);
                }
            }
            Ok(())
        };
        if link.x() {
            check(
                if kind == "trend_chart" {
                    "year_field"
                } else {
                    "x_field"
                },
                "横轴字段",
            )?;
            same(&["x_log", "x_caption", "x_range"], "横轴的刻度、说明或范围")?;
        }
        if link.y() {
            check(
                if kind == "scatter_chart" {
                    "y_field"
                } else {
                    "measure_field"
                },
                "纵轴指标",
            )?;
            same(
                &[
                    "y_log",
                    "y_caption",
                    "y_range",
                    "moving",
                    "combine",
                    "share",
                    "gap_policy",
                ],
                "纵轴的单位、统计方式、刻度或范围",
            )?;
            ensure!(
                kind != "distribution_chart" || config["plot_mode"] == "box",
                "不同直方图的分箱边界可能不同。请将分组作为系列绘制在同一张直方图中"
            );
        }
        if link == Link::Both && kind == "scatter_chart" {
            check("size_field", "点大小字段")?;
            same(&["point_scale"], "点大小比例")?;
        }
        if self.legend {
            ensure!(
                config["plot_mode"] != "box" && !field(config, "series_field").is_empty(),
                "共用图例时请为图表选择系列列。箱线图的分组已在横轴列出"
            );
            check("series_field", "系列列")?;
            same(&["palette", "line_style"], "图例配色或线型")?;
        }
        Ok(alignment)
    }
}
