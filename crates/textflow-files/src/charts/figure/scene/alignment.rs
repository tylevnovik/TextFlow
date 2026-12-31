//! Optional panel coordination. The standalone chart, its cache, identities
//! and contributor rows stay untouched. Only the section uses this scale.
use super::{coordinates::Scale, *};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    #[default]
    Independent,
    X,
    Y,
    Both,
}
impl Link {
    pub fn x(self) -> bool {
        matches!(self, Self::X | Self::Both)
    }
    pub fn y(self) -> bool {
        matches!(self, Self::Y | Self::Both)
    }
}

fn join(a: &mut Scale, b: Scale, name: &str) -> Result<()> {
    ensure!(a.log == b.log, "{name}不能混用对数和线性刻度");
    if a.fixed || b.fixed {
        ensure!(
            *a == b,
            "{name}固定范围不一致。请统一各图上下限，或将它们全部留空"
        );
    } else {
        a.lo = a.lo.min(b.lo);
        a.hi = a.hi.max(b.hi);
    }
    Ok(())
}

pub struct Alignment {
    link: Link,
    legend: bool,
    template: Option<Spec>,
    labels: BTreeSet<String>,
    count: usize,
}
impl Alignment {
    pub fn new(link: Link, legend: bool) -> Self {
        Self {
            link,
            legend,
            template: None,
            labels: BTreeSet::new(),
            count: 0,
        }
    }
    pub fn enabled(&self) -> bool {
        self.link != Link::Independent || self.legend
    }
    /// Read only the plotted points. The caller verifies the source receipt
    /// and the workflow host verifies column roles and units separately.
    pub fn include(&mut self, key: &str, rows: &[Value]) -> Result<()> {
        let (s, ty, data) = decode(key, rows)?;
        self.observe(&s, ty, &data)
    }
    pub(crate) fn add_panel(&mut self, panel: &PanelData) -> Result<()> {
        self.observe(&panel.spec, panel.kind, &panel.data)
    }
    fn observe(&mut self, s: &Spec, ty: Family, data: &[Datum]) -> Result<()> {
        ensure!(
            self.enabled() && self.count < 8,
            "请先选择要共用的标尺或图例，最多 8 张图"
        );

        ensure!(
            matches!(
                ty,
                Family::Trend | Family::Scatter | Family::Bars | Family::Distribution
            ) && s.key != "curve_plot",
            "只有趋势、散点、条柱和分布图可选择共用坐标或图例"
        );
        ensure!(
            !self.link.x() || matches!(ty, Family::Trend | Family::Scatter),
            "共用横轴需要同类的趋势图或散点图"
        );
        let r = s.coordinates.context("请先重算图表以保存完整刻度")?;
        ensure!(r.marks == data.len(), "共用坐标只接受完整的图表结果");
        Coordinates::resolve(s, ty, data)?;
        if self.legend {
            ensure!(s.mode != "box", "箱线图不使用系列图例");
            for d in data {
                ensure!(
                    !d.series.trim().is_empty(),
                    "共用图例时请为每张图指定系列列"
                );
                self.labels.insert(d.series.clone());
                ensure!(
                    self.labels.len() <= 8,
                    "共用图例合计超过 8 个系列，请先筛选"
                );
            }
        }
        if let Some(ref mut a) = self.template {
            ensure!(
                a.key == s.key && a.mode == s.mode,
                "请连接相同类型和绘制方式的图表"
            );
            let target = a.coordinates.as_mut().context("缺少面板坐标")?;
            if self.link.x() {
                ensure!(
                    a.x_caption == s.x_caption,
                    "横轴说明不一致，请核对字段和单位"
                );
                join(
                    target.x.as_mut().context("缺少横轴")?,
                    r.x.context("缺少横轴")?,
                    "横轴",
                )?;
            }
            if self.link.y() {
                ensure!(
                    a.y_caption == s.y_caption,
                    "纵轴说明不一致，请核对字段和单位"
                );
                join(&mut target.y, r.y, "纵轴")?;
            }
            if ty == Family::Scatter && self.link == Link::Both {
                ensure!(
                    a.publication.point_scale == s.publication.point_scale,
                    "两轴共用时，请统一点大小比例"
                );
                target.size_max = target.size_max.max(r.size_max);
            }
            if self.legend {
                ensure!(
                    a.palette == s.palette && a.publication.line_style == s.publication.line_style,
                    "共用图例需要相同配色和线型"
                );
            }
        } else {
            self.template = Some(s.clone());
        }
        self.count += 1;
        Ok(())
    }
    fn reference(&self) -> Result<(&Spec, Coordinates)> {
        ensure!(self.count >= 2, "请至少接入两张可比较的图表");
        let s = self.template.as_ref().context("未读取原图规格")?;
        Ok((s, s.coordinates.context("缺少原始刻度")?))
    }
    pub fn summary(&self) -> Result<String> {
        if !self.enabled() {
            return Ok("各图独立".into());
        }
        let (s, d) = self.reference()?;
        d.check(s, s.checked(&s.key)?)?;
        let mut words = vec![];
        let label = |name: &str, caption: &str, v: Scale| -> Result<String> {
            let labels = v.labels(false)?;
            let log = if v.log { " · 对数" } else { "" };
            Ok(format!(
                "共用{name} {caption}（{} 至 {}{log}）",
                labels[0], labels[5]
            ))
        };
        if self.link.x() {
            words.push(label("横轴", &s.x_caption, d.x.context("图表未保留横轴")?)?);
        }
        if self.link.y() {
            words.push(label("纵轴", &s.y_caption, d.y)?);
        }
        if self.link == Link::Both && d.size_max > 0. {
            words.push(format!("点大小上限 {}", num(d.size_max)));
        }
        if self.legend {
            words.push(format!("共用图例 · {} 个系列", self.labels.len()));
        }
        Ok(words.join("　"))
    }
    // Both page formats use the very same symbols and series order.
    pub(crate) fn symbols(&self) -> Result<Vec<(String, &str)>> {
        if !self.legend {
            return Ok(Vec::new());
        }
        let (s, _) = self.reference()?;
        let c = Canvas {
            svg: String::new(),
            marks: vec![],
            spec: s,
        };
        let mut symbols = Vec::new();
        for (i, g) in self.labels.iter().enumerate() {
            let color = c.color(i);
            let title = escape(g);
            let mut icon = String::new();
            if s.key == "trend_plot" {
                let dash = s.publication.dash(i);
                let _ = write!(
                    icon,
                    r#"<path d="M0 12H46" stroke="{color}" stroke-width="3"{dash}/>"#
                );
            }
            if matches!(s.key.as_str(), "value_plot" | "distribution_plot") {
                let _ = write!(
                    icon,
                    r#"<rect x="11" y="6" width="24" height="12" fill="{color}" rx="2"/>"#
                );
            } else {
                symbol(&mut icon, i, 23., 12., 7., color, &title);
            }
            symbols.push((icon, g.as_str()));
        }
        Ok(symbols)
    }
    pub(crate) fn legend_html(&self) -> Result<String> {
        if !self.legend {
            return Ok(String::new());
        }
        let mut html = String::from(r#"<ul class="series-key" aria-label="共用图例">"#);
        for (icon, label) in self.symbols()? {
            let title = escape(label);
            let _ = write!(
                html,
                r#"<li><svg width="46" height="24" viewBox="0 0 46 24" aria-hidden="true">{icon}</svg><span>{title}</span></li>"#
            );
        }
        html.push_str("</ul>");
        Ok(html)
    }

    pub(crate) fn draw(&self, panel: &PanelData) -> Result<(Chart, Vec<Mark>)> {
        let (a, target) = self.reference()?;
        let (mut s, ty, mut data) = (panel.spec.clone(), panel.kind, panel.data.clone());
        ensure!(s.key == a.key && s.mode == a.mode, "图表设置和组合不符");
        let mut d = s.coordinates.context("缺少原图刻度")?;
        Coordinates::resolve(&s, ty, &data)?;
        if self.link.x() {
            d.x = target.x;
        }
        if self.link.y() {
            d.y = target.y;
        }
        if self.link == Link::Both {
            d.size_max = target.size_max;
        }
        if self.legend {
            d.series = self.labels.len();
            s.publication.show_legend = false;
            for item in &mut data {
                let group = self
                    .labels
                    .iter()
                    .position(|x| *x == item.series)
                    .context("系列不属于该组合")?;
                item.slot = Some(group);
            }
        }
        s.coordinates = Some(d);
        render(&s, ty, &data, &[])
    }
}
