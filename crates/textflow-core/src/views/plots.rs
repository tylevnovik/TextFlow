use super::{choice, param};
use serde_json::{Value, json};
use textflow_compute::frame::object::BarBounds;
use textflow_files::figure::scene::{Family, family};

/// Only an explicit change in an ordinary editor can retire an existing
/// interval. Imports, replays and explicit conflicting requests must still
/// be checked against the original configuration by the executor.
pub fn reconcile_chart_edit(kind: &str, before: &Value, submitted: &Value, next: &mut Value) {
    if kind != "value_chart" {
        return;
    }
    let policy = |c: &Value| {
        BarBounds::policy(
            c["plot_mode"].as_str().unwrap_or_default(),
            c["share"] == true,
            c["combine"].as_str().unwrap_or_default(),
        )
    };
    const BOUNDS: [&str; 2] = ["lower_field", "upper_field"];
    if policy(before) != BarBounds::Enabled
        || policy(next) == BarBounds::Enabled
        || !["plot_mode", "share", "combine"]
            .iter()
            .any(|&key| submitted.get(key).is_some() && next[key] != before[key])
        || BOUNDS.iter().any(|&key| {
            submitted.get(key).is_some()
                || before[key].as_str().is_none_or(|s| s.trim().is_empty())
                || before[key] != next[key]
        })
        || before["lower_field"] == before["upper_field"]
    {
        return;
    }
    for key in BOUNDS {
        next[key] = "".into();
    }
}

pub(super) fn spec(key: &str, title: &str) -> (&'static str, Vec<Value>) {
    let ty = family(key).expect("registered visualization");
    let col = |k: &str, label: &str, value: &str| {
        param(
            k,
            label,
            json!(value),
            "在上游字段中选择，或输入准确的列名。",
        )
    };
    let series = || {
        param(
            "series_field",
            "系列列",
            json!(""),
            "可选。最多 8 个系列。留空表示同一系列。",
        )
    };
    let measure = |default: &str| col("measure_field", "数值列", default);
    let combine = || {
        choice(
            "combine",
            "同一位置有多条记录",
            &[
                ("reject", "指出重复项，等待选择"),
                ("sum", "求和"),
                ("mean", "取算术均值"),
                ("max", "取最大值"),
            ],
        )
    };
    let seed = || {
        param(
            "seed",
            "随机种子",
            json!(42),
            "0 至 4294967295 的整数。相同输入与种子可重现本次选择或布局。",
        )
    };
    let y_log = || {
        param(
            "y_log",
            "纵轴使用对数刻度",
            json!(false),
            "所有值都须为正。使用以 10 为底的对数。",
        )
    };
    let (desc, mut p) = match ty {
        Family::Trend if key == "curve_plot" => (
            "连接分类阈值扫描。同分按同一批次处理。ROC 的虚线是随机参考，PR 阶梯面积对应平均精确率。",
            vec![choice(
                "plot_mode",
                "评价方式",
                &[
                    ("roc", "ROC · 真阳性率与假阳性率"),
                    ("pr", "PR · 精确率与召回率"),
                ],
            )],
        ),
        Family::Trend => (
            "对照同一系列随年份的变化。没有数据的年份默认断线。使用堆积前请确认各系列可以相加。",
            vec![
                col("year_field", "横轴列", "year"),
                measure("tf_in_year"),
                series(),
                param(
                    "series_focus",
                    "只看指定系列",
                    json!(""),
                    "例如填入一个词。留空查看所有系列。",
                ),
                choice(
                    "plot_mode",
                    "趋势类型",
                    &[
                        ("line", "年度折线"),
                        ("stacked", "年度堆积面积"),
                        ("ordered", "连续数轴折线"),
                    ],
                ),
                choice(
                    "gap_policy",
                    "缺失年份",
                    &[
                        ("break", "保留缺口"),
                        ("observed_zero", "在有观测的年份内补零，整年无记录则断开"),
                        ("zero", "所有缺年都补零"),
                        ("connect", "跨缺口连接"),
                    ],
                ),
                combine(),
                param(
                    "moving",
                    "近几年均值",
                    json!(1),
                    "1 至 30。仅使用连续年份，开头按已有年数。补零后再计算，断档后重新计数。",
                ),
                y_log(),
            ],
        ),
        Family::Scatter => (
            "读取已有坐标。可以按组着色，按数值改变大小。点太多时，按内容与固定种子抽取显示范围。",
            vec![
                col("x_field", "横坐标列", "x"),
                col("y_field", "纵坐标列", "y"),
                col("label_field", "对象标签列，可留空", ""),
                series(),
                col("size_field", "点大小列，可留空", ""),
                param(
                    "point_limit",
                    "最多绘制点数",
                    json!(600),
                    "2 到 4096 个点。按显示范围回查。",
                ),
                param(
                    "keep_label",
                    "指定保留的对象",
                    json!(""),
                    "可选。填写能唯一标识对象的标签。",
                ),
                param(
                    "x_log",
                    "横轴使用对数刻度",
                    json!(false),
                    "所有值都须为正。",
                ),
                y_log(),
                seed(),
            ],
        ),
        Family::Heatmap => (
            "按行、列和数值绘图。组内标准化结果需保留同名前缀的 _n、_status 和 _method。斜纹表示缺值或未定义。占比要求非负且合计大于零。",
            vec![
                col("row_field", "行标签列", "term"),
                col("column_field", "列标签列", "year"),
                measure("tf_in_year"),
                choice(
                    "plot_mode",
                    "色阶表示",
                    &[
                        ("raw", "实际值"),
                        ("row", "每行内的占比"),
                        ("column", "每列内的占比"),
                        ("standardized", "组内标准化结果 · 保留组内有效行数"),
                        ("correlation", "相关系数 · 固定 −1 至 1"),
                    ],
                ),
                param(
                    "heat_limit",
                    "色阶上限",
                    json!(0.0),
                    "设为 0 按整张图确定。比较多图可设相同正数，所有值的绝对值都必须在范围内。",
                ),
                choice(
                    "heat_domain",
                    "色阶范围",
                    &[
                        ("auto", "按原图数据和计算方法确定"),
                        ("signed", "正负对称，以零为中心"),
                        ("positive", "从零开始，只接受非负值"),
                    ],
                ),
                col("pair_count_field", "每对有效配对数列", "paired_n"),
                param(
                    "pair_method_field",
                    "相关方法列",
                    json!(""),
                    "可选。在图下注明相关方法，同一张图只允许一种方法。使用「变量相关分析」的结果时选 correlation_method。",
                ),
                param(
                    "pair_status_field",
                    "计算情况列",
                    json!(""),
                    "可选。用来源表中的计算情况解释常数列、样本不足等缺值。",
                ),
                combine(),
            ],
        ),
        Family::Bars => (
            "对比有正负号的数值或多个系列。上下界需与每条记录一一对应。堆积要求各项非负且可以相加。",
            vec![
                col("label_field", "类别列", "term"),
                measure("tf"),
                series(),
                choice(
                    "plot_mode",
                    "多个系列",
                    &[("grouped", "分组并排"), ("stacked", "堆积显示")],
                ),
                choice(
                    "bar_order",
                    "类别顺序",
                    &[("value", "按合计降序"), ("name", "按标签顺序")],
                ),
                combine(),
                param(
                    "share",
                    "换算类别内占比",
                    json!(false),
                    "同一类别全部系列的合计作为分母。",
                ),
                col("lower_field", "误差下界列，可留空", ""),
                col("upper_field", "误差上界列，可留空", ""),
            ],
        ),
        Family::Distribution => (
            "直方图共用等宽分箱。箱线图用线性插值计算四分位数，显示中位数、须和离群数。",
            vec![
                measure("tf"),
                series(),
                choice(
                    "plot_mode",
                    "显示方式",
                    &[("histogram", "等宽直方图"), ("box", "分组箱线图")],
                ),
                param(
                    "bins",
                    "分箱数",
                    json!(10),
                    "2 至 48。最后一个区间含上界。所有值相同时只有一个区间。",
                ),
            ],
        ),
        Family::Network => (
            "查看网络或指定顶点的邻域。可将「网络分组」等接入顶点属性表，按编号设置组别、大小或位置。点边上的圆点定位来源。",
            vec![
                param(
                    "centre",
                    "中心节点",
                    json!(""),
                    "留空查看全网范围，否则填写完整节点名。",
                ),
                param(
                    "depth",
                    "邻域层数",
                    json!(1),
                    "以选定中心为起点，1 至 4 层。",
                ),
                param(
                    "outgoing_only",
                    "有向图仅沿出边",
                    json!(false),
                    "决定邻域成员，成员间原有方向保留。",
                ),
                param("edge_min", "最低边权", json!(0.), "按阈值选边后确定邻域。"),
                param(
                    "edge_limit",
                    "最多显示边数",
                    json!(48),
                    "按边权优先，最多 128 条边和 36 个顶点。",
                ),
                choice(
                    "plot_mode",
                    "位置布局",
                    &[
                        ("force", "力导向布局"),
                        ("circle", "环形布局"),
                        ("fixed", "指定坐标 · 需接入顶点属性表"),
                    ],
                ),
                param(
                    "vertex_id_field",
                    "顶点编号列",
                    json!("object_id"),
                    "接入顶点属性表后生效。每个顶点要有一个唯一编号，和边表端点完全对应。",
                ),
                param(
                    "vertex_group_field",
                    "组别列",
                    json!("group_id"),
                    "接入顶点属性表后生效。相同组使用同一数字和颜色，最多显示 8 组。留空不区分组。",
                ),
                param(
                    "vertex_size_field",
                    "大小依据列",
                    json!(""),
                    "接入顶点属性表后可指定非负数值。留空按制图时入选边的度数。",
                ),
                choice(
                    "vertex_match",
                    "顶点表与网络的范围",
                    &[
                        ("exact", "所有编号一一对应"),
                        ("allow_extra", "忽略属性表中网络没有的顶点"),
                    ],
                ),
                col("vertex_x_field", "顶点横坐标列", "x"),
                col("vertex_y_field", "顶点纵坐标列", "y"),
                choice(
                    "vertex_extent",
                    "指定坐标的范围",
                    &[
                        ("fit", "按全网坐标等比例缩放到图内"),
                        ("unit", "按 0 到 1 直接定位 · 原点在左下"),
                    ],
                ),
                seed(),
            ],
        ),
        Family::Flow => (
            "比较两个阶段的流向。只有同一口径下可相加的数量才能画流向图。每行必须有两端，重复路径相加。",
            vec![
                col("from_field", "起点列", "source"),
                col("to_field", "终点列", "target"),
                measure("count"),
                choice(
                    "flow_unit",
                    "数值含义",
                    &[
                        ("ask", "请选择流量含义"),
                        ("quantity", "同一单位的可加转移量"),
                    ],
                ),
            ],
        ),
    };
    if ty != Family::Network && key != "curve_plot" {
        let mut missing = vec![
            ("error", "指出行号并停止此分支"),
            ("skip", "跳过并记录缺值数"),
        ];
        if ty == Family::Heatmap {
            missing.push(("hatch", "数值留空并画斜纹，保留行列和来源"));
        }
        p.push(choice("plot_missing", "缺少所选字段值", &missing));
        p.push(param(
            "x_caption",
            "横轴说明",
            json!(""),
            "建议写明单位。留空使用对应列名。",
        ));
        p.push(param(
            "y_caption",
            "纵轴说明",
            json!(""),
            "建议写明单位。留空使用对应列名。",
        ));
    }
    p.extend([
        param(
            "view_title",
            "图名",
            json!(title),
            "建议写清研究对象和范围。过长图名会按版面缩短显示。",
        ),
        choice(
            "palette",
            "配色",
            &[
                ("ocean", "蓝绿"),
                ("earth", "暖色"),
                ("ink", "墨色"),
                ("contrast", "高对比"),
            ],
        ),
        param(
            "plot_labels",
            "显示数值或标签",
            json!(ty == Family::Heatmap),
            "空间有限时会减少标注，明细可在结果表查看。",
        ),
    ]);
    if matches!(
        ty,
        Family::Scatter | Family::Trend | Family::Bars | Family::Distribution
    ) {
        p.push(param(
            "grid_lines",
            "显示辅助网格",
            json!(true),
            "不会改变坐标与统计值。",
        ));
    }
    if key != "curve_plot"
        && matches!(
            ty,
            Family::Scatter | Family::Trend | Family::Bars | Family::Distribution
        )
    {
        if matches!(ty, Family::Scatter | Family::Trend) {
            p.push(param(
                "x_range",
                "横轴范围",
                json!(""),
                "留空按整张图定轴。可填写下限..上限，例如 1970..2005。年份填整数，对数轴也填原值。",
            ));
        }
        p.push(param("y_range","纵轴范围",json!(""),"留空按整张图定轴。例 -10..20。需包住所有图元和误差范围。条柱、直方和堆积需含零，对数轴须大于零。"));
    }
    (desc, p)
}
