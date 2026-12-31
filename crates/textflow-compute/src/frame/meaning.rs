//! Carry known measures only through operations that preserve their meaning.
//! A matching spelling is insufficient after a join, pivot or formula.
use super::*;
use std::sync::Arc;
use textflow_files::metrics::{self, Measures, Metric};

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Schema {
    pub columns: Vec<String>,
    pub measures: Arc<Measures>,
}
impl Schema {
    pub fn known(key: &str, columns: Vec<String>) -> Self {
        Self {
            measures: metrics::known(key, &columns).into(),
            columns,
        }
    }
    pub fn archive(a: &Value) -> Self {
        let columns = a["columns"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| f.as_str().map(str::to_owned))
            .collect();
        Self {
            columns,
            measures: metrics::archived(a).into(),
        }
    }

    /// The executor supplies the real output fields. The editor uses the same
    /// projection on zero data. Unknown data-dependent pivot fields stay unknown.
    pub fn derive(&mut self, kind: &str, cfg: &Value, left: &Self, right: &Self) {
        let a = &left.measures;
        let b = &right.measures;
        let mut out = Measures::new();
        let get = |key| text(cfg, key);
        if let Some(step) = Step::from_kind(kind) {
            let Some(fields) = self.step_measures(step, cfg, left, right) else {
                return;
            };
            out = fields;
        } else {
            match kind {
                "result_gate" | "conditional_router" | "manual_review_gate" => {
                    out = a.as_ref().clone();
                }
                "network_chart" => {
                    out = self.measures.as_ref().clone();
                    let measure = if get("vertex_size_field").is_empty() || right.columns.is_empty()
                    {
                        Some(Metric::NetworkDegree)
                    } else {
                        b.get(get("vertex_size_field")).copied()
                    };
                    if let Some(m) = measure {
                        out.insert("source_value".into(), m);
                        out.insert("target_value".into(), m);
                    }
                }
                "heatmap_chart" if get("plot_mode") == "correlation" => {
                    out.insert("y".into(), Metric::Correlation);
                    out.insert("weight".into(), Metric::Paired);
                }
                "heatmap_chart" if get("plot_mode") == "raw" && get("combine") == "reject" => {
                    if let Some(&m) = a.get(get("measure_field")) {
                        out.insert("y".into(), m);
                    }
                }
                "heatmap_chart" if get("plot_mode") == "standardized" => {
                    if let Some(
                        &m @ (Metric::PopulationScore
                        | Metric::SampleScore
                        | Metric::ScaledRange
                        | Metric::ScaledShare),
                    ) = a.get(get("measure_field"))
                    {
                        out.insert("y".into(), m);
                        out.insert("weight".into(), Metric::ScaleCount);
                    }
                }
                "word_cloud" | "ranking_chart" => {
                    if let Some(&m) = a.get("weight") {
                        Arc::make_mut(&mut self.measures).insert("weight".into(), m);
                    }
                    return;
                }
                "map_terms" => {
                    if get("combine") == "reject"
                        && let Some(&m) = a.get(get("weight_field"))
                    {
                        Arc::make_mut(&mut self.measures).insert("weight".into(), m);
                    }
                    return;
                }
                "join_results" => {
                    if left.columns.len() > MAX_COLUMNS || right.columns.len() > MAX_COLUMNS {
                        return;
                    }
                    let keys = join_keys(cfg);
                    let mut names = left.columns.clone();
                    out = a.as_ref().clone();
                    for name in &right.columns {
                        if keys.contains(name) {
                            if b.get(name) != a.get(name) {
                                out.remove(name);
                            }
                            continue;
                        }
                        let dest = combine::joined_name(&names, name);
                        if let Some(&m) = b.get(name) {
                            out.insert(dest.clone(), m);
                        }
                        names.push(dest);
                    }
                }
                _ => return,
            }
        }
        out.retain(|k, _| self.columns.contains(k));
        self.measures = out.into();
    }

    fn step_measures(
        &self,
        step: Step,
        cfg: &Value,
        left: &Self,
        right: &Self,
    ) -> Option<Measures> {
        use Step::*;
        let a = &left.measures;
        let b = &right.measures;
        let mut out = Measures::new();
        let get = |key| text(cfg, key);
        match step {
            FilterRows | UniqueRows | SortRows | DeriveColumn | SelectKeys => {
                out = a.as_ref().clone();
            }
            TermSet => return None,
            StandardizeValues => {
                out = a.as_ref().clone();
                let name = get("new_field");
                let Ok(method) =
                    serde_json::from_value::<standardize::Method>(cfg["scale_method"].clone())
                else {
                    return None;
                };
                out.insert(name.into(), method.metric());
                out.insert(format!("{name}_n"), Metric::ScaleCount);
                out.insert(format!("{name}_offset"), Metric::ScaleOffset);
                out.insert(format!("{name}_divisor"), Metric::ScaleDivisor);
            }
            ConvertColumn | FillMissing => {
                out = a.as_ref().clone();
                if (step == FillMissing && get("missing_mode") == "fill")
                    || (step == ConvertColumn
                        && (get("new_field").is_empty() || get("new_field") == get("field")))
                {
                    out.remove(get("field"));
                }
            }
            SelectColumns => {
                let fields = list(cfg, "columns");
                if fields.is_empty() {
                    out = a.as_ref().clone();
                }
                for field in &fields {
                    let (from, to) = derive::projection_names(field);
                    if let Some(&m) = a.get(from) {
                        out.insert(to.into(), m);
                    }
                }
            }
            AppendRows => {
                for (field, &m) in a.iter().chain(b.iter()) {
                    if (!left.columns.contains(field) || a.get(field) == Some(&m))
                        && (!right.columns.contains(field) || b.get(field) == Some(&m))
                    {
                        out.insert(field.clone(), m);
                    }
                }
            }
            AggregateRows | PivotRows => {
                let keys = list(cfg, "group_by");
                for field in &self.columns {
                    let meaning = if keys.contains(field) {
                        a.get(field).copied()
                    } else {
                        match get("aggregation") {
                            "count" => Some(Metric::Records),
                            "unique" => a.get(get("value_field")).copied(),
                            _ => None,
                        }
                    };
                    if let Some(m) = meaning {
                        out.insert(field.clone(), m);
                    }
                }
            }
            UnpivotRows => {
                let cols = list(cfg, "columns");
                out = a.as_ref().clone();
                for s in &cols {
                    out.remove(s);
                }
                if let Some(m) = cols.first().and_then(|f| a.get(f))
                    && cols.iter().all(|f| a.get(f) == Some(m))
                {
                    out.insert(get("value_field").into(), *m);
                }
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn shape(fields: &[&str]) -> Schema {
        Schema::known("", fields.iter().map(|v| v.to_string()).collect())
    }
    #[test]
    fn same_names_are_not_equivalent_units() {
        let left = Schema::known(
            "frequency_table__2",
            shape(&["term", "tf", "df", "tf_right"]).columns,
        );
        let mut rhs = shape(&["term", "tf"]);
        rhs.derive(
            "select_columns",
            &json!({"columns":"term,df=tf"}),
            &left,
            &Schema::default(),
        );
        let mut joined = shape(&["term", "tf", "df", "tf_right", "tf_right_right"]);
        joined.derive("join_results", &json!({"join_keys":["term"]}), &left, &rhs);
        assert_eq!(joined.measures["tf"], Metric::Tf);
        assert_eq!(joined.measures["tf_right_right"], Metric::Df);
        let mut merged = shape(&["term", "tf", "df"]);
        merged.derive("append_rows", &json!({}), &left, &rhs);
        assert_eq!(merged.measures.get("tf"), None);
        assert_eq!(merged.measures["df"], Metric::Df);
        merged.derive(
            "aggregate_rows",
            &json!({"aggregation":"count","new_field":"tf","group_by":"term"}),
            &left,
            &rhs,
        );
        assert_eq!(merged.measures["tf"], Metric::Records);
        let mut spread = shape(&["term", "val"]);
        spread.derive(
            "unpivot_rows",
            &json!({"columns":"tf,df","value_field":"val"}),
            &left,
            &rhs,
        );
        assert!(spread.measures.is_empty());
        assert!(
            Schema::known("source_rows", left.columns)
                .measures
                .is_empty()
        );
    }
}
