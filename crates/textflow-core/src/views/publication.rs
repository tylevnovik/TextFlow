//! Publication controls belong to individual figures, never to analysis nodes.
use super::{choice, param};
use serde_json::{Value, json};

pub(super) fn controls(key: &str, p: &mut Vec<Value>) {
    p.extend([
        param("figure_width_mm","出版宽度（毫米）",json!(0),
            "0 沿用默认尺寸。可填 60 至 210，例如单栏 85、双栏 170。PNG 像素还由保存节点的 DPI 决定。"),
        choice("font_family","字体类别",&[("sans","无衬线 · 黑体"),("serif","衬线 · 宋体")]),
        choice("font_weight","字重",&[("auto","自动"),("regular","常规"),("medium","中等"),("bold","粗体")]),
        param("font_scale","字号比例（%）",json!(100),"85 至 115。过长的标签会缩短，原值保留在表中。"),
        param("show_brand","在页脚显示软件名",json!(true),"仅控制图片左下方的署名，不影响运行记录或数据来源。"),
    ]);
    if matches!(
        key,
        "trend_plot"
            | "scatter_plot"
            | "value_plot"
            | "heatmap_plot"
            | "term_cloud"
            | "term_ranking"
    ) {
        p.push(param(
            "show_legend",
            "显示图例",
            json!(true),
            "有分组时显示组别，热图显示色标。并排比较前请核对单位与刻度。",
        ));
    }
    if matches!(key, "trend_plot" | "scatter_plot" | "curve_plot") {
        p.push(param(
            "point_scale",
            "点大小（%）",
            json!(100),
            "65 至 150。改变图中点的尺寸，不改动数值和排名。",
        ));
    }
    if key == "trend_plot" {
        p.push(choice(
            "line_style",
            "线型",
            &[
                ("solid", "实线"),
                ("dashed", "虚线"),
                ("alternate", "按系列交替"),
            ],
        ));
    }
    if key == "curve_plot" {
        p.push(choice(
            "line_style",
            "线型",
            &[("solid", "实线"), ("dashed", "虚线")],
        ));
    }
    if key == "term_cloud" {
        p.extend([
            choice(
                "cloud_scale",
                "字号与权重",
                &[
                    ("balanced", "兼顾排名与权重"),
                    ("root", "权重开平方"),
                    ("linear", "按权重比例"),
                    ("log", "加一后取对数"),
                ],
            ),
            param(
                "cloud_spacing",
                "词间留白",
                json!(10),
                "2 至 32，以 1200 宽的画布为准。留白越大，能排入的词可能越少。",
            ),
            param(
                "cloud_seed",
                "布局种子",
                json!(0),
                "0 至 4294967295 的整数。调整词的位置，词项和权重保持不变。",
            ),
        ]);
    }
    if key == "term_ranking" {
        p.extend([
            param(
                "rank_ascending",
                "从低到高排列",
                json!(false),
                "先选权重最高的若干项，再在图中调整显示顺序。",
            ),
            param(
                "rank_values",
                "显示条末数值",
                json!(true),
                "只控制图中的数字。结果表和图形提示仍保留权重。",
            ),
        ]);
    }
}
