//! Built-in row transforms. Persist only the identifiers, never the enum's
//! discriminant. Plugins, gates and typed research objects have other contracts.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inputs {
    Single,
    Pair,
}

impl Inputs {
    pub const fn ports(self) -> &'static [&'static str] {
        match self {
            Self::Single => &["table_in"],
            Self::Pair => &["left_table_in", "right_table_in"],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Columns {
    Preserve,
    Project,
    Fill,
    Pivot,
}

#[derive(Clone, Copy, Debug)]
pub struct StepSpec {
    pub kind: &'static str,
    pub title: &'static str,
    pub out: &'static str,
    pub inputs: Inputs,
    columns: Columns,
}

// Keep the old tuple slice for consumers that just enumerate titles and keys.
// The enum makes dispatch, measure propagation and the host's form exhaustive.
macro_rules! steps {
    ($($step:ident => ($kind:literal, $title:literal, $out:literal, $inputs:ident, $columns:ident),)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Step { $($step,)+ }

        pub const STEPS: &[(&str, &str, &str)] = &[$(($kind, $title, $out),)+];

        impl Step {
            pub const ALL: &'static [Self] = &[$(Self::$step,)+];

            pub fn from_kind(kind: &str) -> Option<Self> {
                match kind {
                    $($kind => Some(Self::$step),)+
                    _ => None,
                }
            }

            pub fn from_output(base: &str) -> Option<Self> {
                match base {
                    $($out => Some(Self::$step),)+
                    _ => None,
                }
            }

            pub const fn spec(self) -> &'static StepSpec {
                match self {
                    $(Self::$step => &StepSpec {
                        kind: $kind, title: $title, out: $out,
                        inputs: Inputs::$inputs, columns: Columns::$columns,
                    },)+
                }
            }
        }
    };
}

steps! {
    SelectColumns => ("select_columns", "选择与改名", "selected_rows", Single, Project),
    ConvertColumn => ("convert_column", "转换列类型", "converted_rows", Single, Project),
    FillMissing => ("fill_missing", "处理缺失值", "filled_rows", Single, Fill),
    FilterRows => ("filter_rows", "筛选数据行", "filtered_rows", Single, Preserve),
    SortRows => ("sort_rows", "排序与截取", "sorted_rows", Single, Preserve),
    UniqueRows => ("unique_rows", "按键去重", "unique_rows", Single, Preserve),
    DeriveColumn => ("derive_column", "计算新列", "derived_rows", Single, Project),
    StandardizeValues => ("standardize_values", "组内标准化", "standardized_rows", Single, Project),
    AggregateRows => ("aggregate_rows", "分组汇总", "grouped_rows", Single, Project),
    AppendRows => ("append_rows", "纵向追加", "appended_rows", Pair, Project),
    PivotRows => ("pivot_rows", "长表转宽表", "pivoted_rows", Single, Pivot),
    UnpivotRows => ("unpivot_rows", "宽表转长表", "unpivoted_rows", Single, Project),
    SelectKeys => ("select_keys", "按键回选", "matched_rows", Pair, Project),
    TermSet => ("term_set", "提取词集合", "term_set_rows", Single, Project),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderUse {
    /// Show known columns even while configuring a column-preserving node.
    Suggest,
    /// Reject invalid fields, but never promise a data-dependent pivot header.
    Validate,
}

impl Step {
    /// Term sets describe newly counted values, not the input's units.
    pub fn inherited_inputs(self) -> Option<Inputs> {
        (self != Self::TermSet).then_some(self.spec().inputs)
    }

    /// Empty frames carry names only. Never scan data or attempt to infer
    /// actual pivot values or imputation statistics in the editor.
    pub fn header(
        self,
        cfg: &Value,
        left: &Frame,
        right: Option<&Frame>,
        usage: HeaderUse,
    ) -> Result<Option<Vec<String>>> {
        ensure!(
            left.rows.is_empty() && right.is_none_or(|f| f.rows.is_empty()),
            "列预检只接受空表头"
        );
        let policy = self.spec().columns;
        if usage == HeaderUse::Suggest
            && (policy == Columns::Preserve
                || policy == Columns::Fill && cfg["missing_mode"] != "flag")
        {
            return Ok(Some(left.columns.clone()));
        }
        if policy == Columns::Fill && matches!(text(cfg, "missing_mode"), "mean" | "median") {
            left.require(text(cfg, "field"))?;
            return Ok(Some(left.columns.clone()));
        }
        let out = self.apply(cfg, left, right, &RunControl::default())?;
        out.check()?;
        Ok((usage == HeaderUse::Suggest || policy != Columns::Pivot).then_some(out.columns))
    }

    pub(super) fn apply(
        self,
        cfg: &Value,
        left: &Frame,
        right: Option<&Frame>,
        control: &RunControl,
    ) -> Result<Frame> {
        use Step::*;
        let rhs = || right.context("请连接右表");
        match self {
            SelectColumns => derive::project(left, cfg, control),
            ConvertColumn | FillMissing | DeriveColumn => {
                derive::calculate(self, left, cfg, control)
            }
            StandardizeValues => standardize::run(left, cfg, control),
            FilterRows => filter(left, cfg, control),
            SortRows => sort(left, cfg, control),
            UniqueRows | TermSet => aggregate::unique(left, cfg, self == TermSet, control),
            AggregateRows | PivotRows => aggregate::group(left, cfg, self == PivotRows, control),
            UnpivotRows => aggregate::unpivot(left, cfg, control),
            AppendRows => combine::append(left, rhs()?, cfg, control),
            SelectKeys => combine::subset(left, rhs()?, cfg, control),
        }
    }
}

#[cfg(test)]
mod tests;
