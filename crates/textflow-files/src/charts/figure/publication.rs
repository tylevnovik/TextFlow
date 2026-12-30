//! The same physical page and typography travel with the result, the preview
//! and a reissued report. No font name or SVG fragment comes from user text.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Copy, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Family {
    #[default]
    Sans,
    Serif,
}

#[derive(Debug, Copy, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Weight {
    #[default]
    Auto,
    Regular,
    Medium,
    Bold,
}

#[derive(Debug, Copy, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Line {
    #[default]
    Solid,
    Dashed,
    Alternate,
}

#[derive(Debug, Copy, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Scaling {
    #[default]
    Balanced,
    Root,
    Linear,
    Log,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct Publication {
    /// Zero is the default 1800 px at 320 DPI.
    pub figure_width_mm: u16,
    pub font_family: Family,
    pub font_weight: Weight,
    pub font_scale: u16,
    pub show_legend: bool,
    pub show_brand: bool,
    pub line_style: Line,
    pub point_scale: u16,
    pub cloud_scale: Scaling,
    pub cloud_spacing: u16,
    pub cloud_seed: u32,
    pub rank_ascending: bool,
    pub rank_values: bool,
}

impl Default for Publication {
    fn default() -> Self {
        Self {
            figure_width_mm: 0,
            font_family: Family::Sans,
            font_weight: Weight::Auto,
            font_scale: 100,
            show_legend: true,
            show_brand: true,
            line_style: Line::Solid,
            point_scale: 100,
            cloud_scale: Scaling::Balanced,
            cloud_spacing: 10,
            cloud_seed: 0,
            rank_ascending: false,
            rank_values: true,
        }
    }
}

impl Publication {
    pub fn from_config(value: &Value) -> Result<Self> {
        let spec = Self::deserialize(value)
            .context("请核对版式、字体和图形设置，需要数量的地方请用非负整数")?;
        spec.check()?;
        Ok(spec)
    }
    pub(in crate::charts) fn terms(row: &Value) -> Result<Self> {
        if row["view_spec"].is_null() {
            return Ok(Self::default());
        }
        let raw = row["view_spec"]
            .as_str()
            .context("词项图规格需要使用保存的版式")?;
        ensure!(raw.len() <= 8192, "词项图版式过长");
        let style: Self = serde_json::from_str(raw)?;
        style.check()?;
        Ok(style)
    }
    pub fn check(&self) -> Result<()> {
        ensure!(
            self.figure_width_mm == 0 || (60..=210).contains(&self.figure_width_mm),
            "出版宽度应为 60 至 210 毫米，填 0 使用默认尺寸"
        );
        ensure!(
            (85..=115).contains(&self.font_scale),
            "字号比例应为 85 至 115"
        );
        ensure!(
            (65..=150).contains(&self.point_scale),
            "点大小比例应为 65 至 150"
        );
        ensure!(
            (2..=32).contains(&self.cloud_spacing),
            "词间留白应为 2 至 32"
        );
        Ok(())
    }

    pub(in crate::charts) fn size(&self, size: u32) -> u32 {
        (size * u32::from(self.font_scale) + 50) / 100
    }

    pub(in crate::charts) fn cap(&self, cap: usize) -> usize {
        (cap * 100 / usize::from(self.font_scale.max(100))).max(1)
    }

    pub(in crate::charts) fn dash(&self, group: usize) -> &'static str {
        match self.line_style {
            Line::Solid => "",
            Line::Dashed => r#" stroke-dasharray="12 7""#,
            Line::Alternate => [
                "",
                r#" stroke-dasharray="12 7""#,
                r#" stroke-dasharray="4 5""#,
                r#" stroke-dasharray="15 5 4 5""#,
            ][group % 4],
        }
    }
}

impl Publication {
    pub(in crate::charts) fn frame(&self, title: &str, subtitle: &str, body: &str) -> String {
        let page = match self.figure_width_mm {
            0 => r#"width="1200" height="740""#.to_owned(),
            w => format!(
                r#"width="{w}mm" height="{:.6}mm""#,
                f64::from(w) * 740. / 1200.
            ),
        };
        let fonts = match self.font_family {
            Family::Sans => {
                "Microsoft YaHei UI,Microsoft YaHei,PingFang SC,Noto Sans CJK SC,SimHei,Arial,sans-serif"
            }
            Family::Serif => {
                "SimSun,Songti SC,Noto Serif CJK SC,Source Han Serif SC,STSong,Times New Roman,serif"
            }
        };
        let weight = self.weight();
        let (heading, small) = (self.size(36), self.size(22));
        let footer = if self.show_brand {
            r##"<text x="46" y="710" font-size="18" fill="#5B7190">TextFlow Studio</text>"##
        } else {
            ""
        };
        format!(
            r##"<svg {page} viewBox="0 0 1200 740" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="{title}">
<rect width="1200" height="740" fill="#ffffff" rx="20"/>
<g font-family="{fonts}" font-weight="{weight}" fill="#162840">
<rect x="45" y="45" width="7" height="48" rx="3" fill="#0870df"/>
<text x="71" y="82" font-size="{heading}" font-weight="700">{title}</text>
<text x="1150" y="77" text-anchor="end" font-size="{small}" fill="#526A86">{subtitle}</text>
<path d="M45 121H1155M45 666H1155" stroke="#DDE6F4" stroke-width="2"/>
{body}
{footer}
</g></svg>"##
        )
    }
    fn weight(&self) -> u32 {
        match self.font_weight {
            Weight::Auto | Weight::Regular => 400,
            Weight::Medium => 500,
            Weight::Bold => 700,
        }
    }
    pub(in crate::charts) fn cloud_weight(&self) -> u32 {
        match self.font_weight {
            Weight::Auto => 600,
            Weight::Regular => 400,
            Weight::Medium => 500,
            Weight::Bold => 700,
        }
    }
}

#[cfg(test)]
mod tests;
