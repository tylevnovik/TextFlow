//! A transform field declares its editor role, disclosure and dependencies
//! together. Only the original JSON parameter is published in the catalog.
use crate::workflow::{ParameterState, Tier};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::LazyLock};
use textflow_compute::frame::Step;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColumnPicker {
    pub slot: usize,
    pub multiple: bool,
    pub blank: Option<&'static str>,
    pub required: bool,
    pub show_empty_list: bool,
}

impl ColumnPicker {
    fn single(slot: usize) -> Self {
        Self {
            slot,
            multiple: false,
            blank: None,
            required: false,
            show_empty_list: false,
        }
    }
    fn group() -> Self {
        Self {
            multiple: true,
            ..Self::single(0)
        }
    }
}

enum When {
    Always,
    Equals(&'static str, &'static str),
    FilterValue,
    Measure,
    Operand,
    Constant,
}

pub(crate) struct Field {
    value: Value,
    picker: Option<ColumnPicker>,
    pub(crate) tier: Tier,
    when: When,
}

impl Field {
    fn new(value: Value) -> Self {
        Self {
            value,
            picker: None,
            tier: Tier::Basic,
            when: When::Always,
        }
    }
    fn column(mut self, picker: ColumnPicker) -> Self {
        self.picker = Some(picker);
        self
    }
    fn advanced(mut self) -> Self {
        self.tier = Tier::Advanced;
        self
    }
    fn when(mut self, when: When) -> Self {
        self.when = when;
        self
    }
    pub(crate) fn state<'a>(&self, get: impl Fn(&str) -> &'a str) -> ParameterState {
        use ParameterState::*;
        match self.when {
            When::Equals(k, v) if get(k) != v => Requires(k, v),
            When::FilterValue if matches!(get("operator"), "missing" | "present") => {
                Requires("operator", "eq")
            }
            When::Measure if get("aggregation") == "count" => Requires("aggregation", "sum"),
            When::Operand | When::Constant
                if matches!(get("calculation"), "length" | "ln" | "trim" | "lowercase") =>
            {
                Requires("calculation", "add")
            }
            When::Constant if !get("other_field").is_empty() => {
                NeedsInput("other_field", "如需使用常数，请先清空右侧列。")
            }
            _ => Shown,
        }
    }
}

type Form = (&'static str, Vec<Field>);
static FORMS: LazyLock<HashMap<Step, Form>> =
    LazyLock::new(|| Step::ALL.iter().map(|&step| (step, form(step))).collect());

pub(super) fn spec(step: Step) -> (&'static str, Vec<Value>) {
    let (desc, fields) = &FORMS[&step];
    (
        desc,
        fields.iter().map(|field| field.value.clone()).collect(),
    )
}

pub(crate) fn table_field(kind: &str, key: &str) -> Option<&'static Field> {
    FORMS
        .get(&Step::from_kind(kind)?)?
        .1
        .iter()
        .find(|f| f.value["param_id"] == key)
}

fn param(key: &str, label: &str, default: Value, hint: &str) -> Field {
    Field::new(super::param(key, label, default, hint))
}

fn choice(key: &str, label: &str, options: &[(&str, &str)]) -> Field {
    Field::new(super::choice(key, label, options))
}

fn col(key: &str, label: &str) -> Field {
    param(key, label, json!(""), "从当前输入表选列，或填写完整列名。")
        .column(ColumnPicker::single(0))
}
fn name(default: &str) -> Field {
    param(
        "new_field",
        "结果列名",
        json!(default),
        "避免与现有列重名。",
    )
}
fn ty() -> Field {
    choice(
        "data_type",
        "目标类型",
        &[
            ("number", "数值"),
            ("text", "文本"),
            ("integer", "整数"),
            ("year", "四位年份"),
            ("boolean", "是或否"),
        ],
    )
}
fn invalid() -> Field {
    choice(
        "invalid",
        "遇到无效值",
        &[("error", "停止此分支并指出行号"), ("null", "记为空并计数")],
    )
    .advanced()
}
fn keys(key: &str, label: &str) -> Field {
    param(
        key,
        label,
        json!(""),
        "按顺序填写列名，多个列名用逗号分隔。",
    )
}
fn form(step: Step) -> (&'static str, Vec<Field>) {
    use Step::*;
    let source = || col("field", "数据列");
    match step {
        SelectColumns => (
            "只保留需要的列，按填写顺序排列。原表仍可从上一步查看。",
            vec![param(
                "columns",
                "选列与改名",
                json!(""),
                "例如 term=词项,tf=出现次数。留空保留全部列。",
            )],
        ),
        ConvertColumn => (
            "转换前先检查缺失和无效值。编码或前导零有意义时请保留文本。",
            vec![
                source(),
                ty(),
                param(
                    "new_field",
                    "新列名",
                    json!(""),
                    "留空在当前列转换，填写新列名可同时保留原值。",
                ),
                invalid(),
            ],
        ),
        FillMissing => (
            "把空白文本和空值视为缺失。数字 0 会被保留。",
            vec![
                source(),
                choice(
                    "missing_mode",
                    "缺值处理",
                    &[
                        ("flag", "增加缺失标记"),
                        ("drop", "剔除缺值行"),
                        ("fill", "按指定值填入"),
                        ("mean", "按均值填入"),
                        ("median", "按中位数填入"),
                        ("error", "遇到缺值停止此分支"),
                    ],
                ),
                name("缺失").when(When::Equals("missing_mode", "flag")),
                param(
                    "replacement",
                    "指定值",
                    json!("0"),
                    "只在选择指定值时使用。",
                )
                .when(When::Equals("missing_mode", "fill")),
                ty().when(When::Equals("missing_mode", "fill")),
            ],
        ),
        FilterRows => (
            "只保留满足条件的行。缺失值需要明确选择是否保留。",
            vec![
                source(),
                choice(
                    "operator",
                    "条件",
                    &[
                        ("eq", "等于"),
                        ("neq", "不等于"),
                        ("contains", "包含"),
                        ("in", "属于列表"),
                        ("not_in", "不属于列表"),
                        ("gt", "大于"),
                        ("gte", "大于等于"),
                        ("lt", "小于"),
                        ("lte", "小于等于"),
                        ("missing", "缺值"),
                        ("present", "有值"),
                    ],
                ),
                param(
                    "values_text",
                    "比较值",
                    json!(""),
                    "列表使用逗号分隔。大小比较使用数字，缺值判断不需要填。",
                )
                .when(When::FilterValue),
            ],
        ),
        SortRows => (
            "稳定排序后选前几行。缺值总在最后，分值相同的行保持原顺序。",
            vec![
                source(),
                choice(
                    "direction",
                    "方向",
                    &[("desc", "从大到小"), ("asc", "从小到大")],
                ),
                choice(
                    "order_type",
                    "排序依据",
                    &[("numeric", "数值"), ("text", "文本")],
                ),
                param("limit", "保留前几行", json!(0), "0 表示保留全部。"),
                param(
                    "keep_ties",
                    "保留末位并列",
                    json!(true),
                    "最后一行出现并列时保留并列项。",
                )
                .advanced(),
            ],
        ),
        UniqueRows => (
            "按一列或多列识别重复行，保留各组原始行号。",
            vec![
                keys("keys", "去重依据"),
                choice(
                    "keep",
                    "遇到重复",
                    &[
                        ("first", "保留第一行"),
                        ("last", "保留末行"),
                        ("reject", "停止并指出重复行"),
                    ],
                ),
            ],
        ),
        DeriveColumn => (
            "由已有列计算一个新值。除数为零时留空并计数。",
            vec![
                col("field", "左列"),
                choice(
                    "calculation",
                    "计算方法",
                    &[
                        ("add", "加"),
                        ("subtract", "减"),
                        ("multiply", "乘"),
                        ("divide", "除"),
                        ("percentage", "占比 × 100"),
                        ("ln", "自然对数"),
                        ("length", "字符数"),
                        ("trim", "去首尾空白"),
                        ("lowercase", "转小写"),
                        ("concat", "拼接文本"),
                    ],
                ),
                col("other_field", "右列")
                    .column(ColumnPicker {
                        blank: Some("改用右侧常数"),
                        ..ColumnPicker::single(0)
                    })
                    .when(When::Operand),
                param(
                    "constant",
                    "右侧常数",
                    json!(""),
                    "不填右列时可以填常数。单列计算无需填写。",
                )
                .when(When::Constant),
                param(
                    "concat_separator",
                    "拼接分隔符",
                    json!(""),
                    "放在两列之间，最多 32 个字符。右侧缺值时只保留左侧，左侧缺值时结果留空。",
                )
                .when(When::Equals("calculation", "concat")),
                name("计算值"),
                invalid(),
            ],
        ),
        StandardizeValues => (
            "在整张表或各组内换算一个数值列，保留原值、有效行数、基准值、除数与缺值原因。",
            vec![
                col("value_field", "要换算的列"),
                param(
                    "group_by",
                    "按哪些列分组",
                    json!(""),
                    "留空使用整张输入表。绘制热图时，选行名列可以在每行内换算。",
                )
                .column(ColumnPicker::group()),
                choice(
                    "scale_method",
                    "换算方法",
                    &[
                        ("ask", "请选择统计口径"),
                        ("population", "总体标准分 · 方差除以 n"),
                        ("sample", "样本标准分 · 方差除以 n−1"),
                        ("minmax", "极差归一 · 最小值到最大值映射为 0 到 1"),
                        ("share", "组内占比 · 非负可加值除以组内合计"),
                    ],
                ),
                choice(
                    "scale_missing",
                    "遇到缺失值",
                    &[
                        ("error", "停止并指出缺值行"),
                        ("keep", "不计入分母，原行保留空值"),
                    ],
                ),
                param(
                    "new_field",
                    "结果列名",
                    json!("scaled"),
                    "同时生成同前缀的 _n、_offset、_divisor、_method、_status 列。",
                ),
            ],
        ),
        AggregateRows | PivotRows => {
            let mut params = vec![
                param(
                    "group_by",
                    "按哪些列分组",
                    json!(""),
                    "多列用逗号分隔。留空汇总整张表。",
                )
                .column(ColumnPicker::group()),
                col("value_field", "度量列").when(When::Measure),
                choice(
                    "aggregation",
                    "汇总方式",
                    &[
                        ("count", "行数"),
                        ("unique", "要求每组只有一行"),
                        ("nonempty", "非空数"),
                        ("distinct", "不同非空值的个数"),
                        ("sum", "总和"),
                        ("mean", "平均值"),
                        ("median", "中位数"),
                        ("min", "最小值"),
                        ("max", "最大值"),
                        ("stddev", "样本标准差"),
                    ],
                ),
            ];
            if step == PivotRows {
                params.insert(1, col("pivot_field", "转为列名的字段"));
                (
                    "把不同取值展开成列。没有观测的组合保留为空，重复观测按所选方式汇总。",
                    params,
                )
            } else {
                params.push(name("汇总值"));
                (
                    "每组输出一行。统计行数时无需度量列，数值计算忽略缺值并记录数量。",
                    params,
                )
            }
        }
        UnpivotRows => (
            "将并列的年份或度量列逐行展开，其余列作为标识保留。",
            vec![
                keys("columns", "要展开的列"),
                param(
                    "name_field",
                    "原列名写入",
                    json!("指标"),
                    "展开后保存原字段名的列。",
                ),
                param(
                    "value_field",
                    "原数值写入",
                    json!("数值"),
                    "展开后保存原单元格值的列。",
                ),
                param(
                    "drop_missing",
                    "省略缺值",
                    json!(false),
                    "省略的格子会在运行中计数。",
                ),
            ],
        ),
        AppendRows => (
            "先放左表，再追加右表。按列名对齐，可标记每一行来自哪张表。",
            vec![
                choice(
                    "align",
                    "列名不同时",
                    &[
                        ("strict", "停止并提示对齐"),
                        ("union", "保留所有列，缺项留空"),
                    ],
                ),
                param(
                    "source_field",
                    "来源标记列",
                    json!(""),
                    "填写新列名标记 left 或 right，留空不添加。",
                ),
            ],
        ),
        SelectKeys => (
            "用右表的键选出左表数据。键按值和类型精确匹配，右表重复不会放大行数。",
            vec![
                col("field", "左表键"),
                col("right_field", "右表键").column(ColumnPicker::single(1)),
                choice(
                    "membership",
                    "保留左表中",
                    &[
                        ("include", "能在右表找到的行"),
                        ("exclude", "未在右表找到的行"),
                    ],
                ),
            ],
        ),
        TermSet => (
            "提取非空词项，去除首尾空白，按首次出现顺序去重并保留来源计数。",
            vec![
                col("field", "词项列"),
                param(
                    "case_sensitive",
                    "区分大小写",
                    json!(true),
                    "关闭时转为小写后去重。",
                ),
            ],
        ),
    }
}

fn object_slot(kind: &str, key: &str) -> Option<usize> {
    match (kind, key) {
        ("correlate_columns", "numeric_columns") => Some(0),
        (
            "matrix_study",
            "id_field"
            | "title_field"
            | "year_field"
            | "kind_field"
            | "research_group_field"
            | "institution_field"
            | "discipline_field",
        ) => Some(1),
        ("group_institutions", "id_field" | "institution_field" | "year_field") => Some(1),
        ("class_evaluation" | "class_curve", "truth_id" | "truth_field") => Some(1),
        ("select_documents" | "class_scores", "id_field") => Some(0),
        (
            _,
            "measure_field" | "year_field" | "x_field" | "y_field" | "series_field" | "size_field"
            | "label_field" | "lower_field" | "upper_field" | "row_field" | "column_field"
            | "pair_count_field" | "pair_status_field" | "pair_method_field" | "from_field"
            | "to_field",
        ) if textflow_compute::frame::object::operation(kind)
            .is_some_and(|o| o.role == "Figure") =>
        {
            Some(0)
        }
        ("term_matrix", "id_field" | "term_field" | "count_field" | "order_field")
        | ("vector_matrix", "id_field" | "vector_field" | "order_field")
        | ("map_members", "id_field" | "group_field") => Some(0),
        (
            "network_chart",
            "vertex_id_field" | "vertex_group_field" | "vertex_size_field" | "vertex_x_field"
            | "vertex_y_field",
        ) => Some(1),
        ("edge_graph", "from_field" | "to_field" | "weight_field") => Some(0),
        ("map_terms", "term_field" | "weight_field" | "term_group_field") => Some(0),
        (_, "field" | "other_field")
            if textflow_compute::frame::object::operation(kind).is_some() =>
        {
            Some(0)
        }
        _ => None,
    }
}

pub fn column_picker(kind: &str, key: &str) -> Option<ColumnPicker> {
    if (kind, key) == ("save_wav", "speech_column") {
        return Some(ColumnPicker {
            required: true,
            ..ColumnPicker::single(0)
        });
    }
    if let Some(field) = table_field(kind, key) {
        return field.picker;
    }
    let slot = object_slot(kind, key)?;
    let multiple = matches!((kind, key), ("correlate_columns", "numeric_columns"));
    let blank = match (kind, key) {
        ("edge_graph", "weight_field") => Some("每行权重为 1"),
        ("map_terms", "term_group_field") => Some("不分组，按词项合并"),
        ("scatter_chart", "label_field") => Some("不使用此列"),
        (
            _,
            "series_field" | "size_field" | "lower_field" | "upper_field" | "pair_status_field"
            | "pair_method_field" | "vertex_group_field" | "vertex_size_field",
        ) if kind.ends_with("_chart") => Some("不使用此列"),
        _ => None,
    };
    Some(ColumnPicker {
        slot,
        multiple,
        blank,
        show_empty_list: multiple,
        required: key == "term_field" || (key == "weight_field" && kind == "map_terms"),
    })
}

pub fn column_slot(kind: &str, key: &str) -> Option<usize> {
    column_picker(kind, key).map(|picker| picker.slot)
}

pub fn multiple_columns(kind: &str, key: &str) -> bool {
    column_picker(kind, key).is_some_and(|picker| picker.multiple)
}
