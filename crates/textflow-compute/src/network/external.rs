//! The graph constructor normalizes an explicit edge list, preserving a link
//! to every source row. No orientation is inferred from endpoint spelling.
use super::{Backbone, Community, Graph, communities, metrics, paths, round};
use crate::{
    AnalysisTuning, RunControl,
    frame::{Frame, Origin, object::Operation},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
fn field<'a>(c: &'a Value, k: &str) -> &'a str {
    c[k].as_str().unwrap_or("").trim()
}
fn endpoint(v: &Value, i: usize) -> Result<String> {
    let s = match v {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) if n.is_i64() || n.is_u64() => n.to_string(),
        _ => bail!("第 {} 行的端点应是非空文本或整数", i + 1),
    };
    ensure!(
        !s.is_empty() && s.len() <= 1024,
        "第 {} 行的端点为空或过长",
        i + 1
    );
    Ok(s)
}
fn construct(op: &Operation, c: &Value, input: &Frame, control: &RunControl) -> Result<Frame> {
    let directed = field(c, "direction") == "directed";
    let (from, to, weight) = (
        field(c, "from_field"),
        field(c, "to_field"),
        field(c, "weight_field"),
    );
    let mut pairs = BTreeMap::<(String, String), (f64, Vec<Origin>)>::new();
    let mut loops = Vec::new();
    let mut duplicates = 0;
    for (i, row) in input.rows.iter().enumerate() {
        if i.is_multiple_of(256) {
            control.check()?;
        }
        let (mut a, mut b) = (endpoint(&row[from], i)?, endpoint(&row[to], i)?);
        let w = if weight.is_empty() {
            1.
        } else {
            row[weight]
                .as_f64()
                .or_else(|| field(row, weight).parse().ok())
                .filter(|v| v.is_finite() && *v > 0. && *v <= 1e100)
                .with_context(|| format!("第 {} 行的边权重不是有限正数", i + 1))?
        };
        if a == b {
            ensure!(
                field(c, "loop_mode") == "drop",
                "第 {} 行起点与终点相同。请修正或明确排除自环。",
                i + 1
            );
            loops.push(i);
            continue;
        }
        if !directed && a > b {
            std::mem::swap(&mut a, &mut b);
        }
        let (value, origins) = pairs.entry((a, b)).or_default();
        if !origins.is_empty() {
            ensure!(
                c["duplicate_mode"] != "reject",
                "第 {} 行重复了第 {} 行的边，请修正或选择合并方式。",
                i + 1,
                origins[0].1 + 1
            );
            duplicates += 1;
        }
        *value = if c["duplicate_mode"] == "max" {
            value.max(w)
        } else {
            *value + w
        };
        origins.push(Origin(0, i));
    }
    let mut out = Frame::new(op.labels(), vec![])?;
    let nodes = pairs
        .keys()
        .flat_map(|(a, b)| [a, b])
        .collect::<HashSet<_>>()
        .len();
    out.audit = json!({"nodes":nodes,"edges":pairs.len(),"directed":directed,"duplicates":duplicates,
        "duplicate_mode":c["duplicate_mode"],"weight_field":weight,"excluded_count":loops.len(),
        "exclusions":{"self_loop":loops.len()},"excluded_examples":loops.iter().take(32).collect::<Vec<_>>()});
    for ((a, b), (w, origins)) in pairs {
        out.push(json!({"source":a,"target":b,"weight":w,"directed":directed,"observations":origins.len()}),origins)?;
    }
    Ok(out)
}
pub(crate) fn run(op: &Operation, c: &Value, input: &Frame, control: &RunControl) -> Result<Frame> {
    if op.kind == "edge_graph" {
        return construct(op, c, input, control);
    }
    let directed = input.audit["directed"]
        .as_bool()
        .context("网络缺少方向声明，请从边表重新构建")?;
    let mut pairs = Vec::with_capacity(input.rows.len());
    let mut incident = HashMap::<&str, Vec<Origin>>::new();
    let mut by_pair = HashMap::new();
    for (i, row) in input.rows.iter().enumerate() {
        if i.is_multiple_of(256) {
            control.check()?;
        }
        let (a, b) = (field(row, "source"), field(row, "target"));
        let w = row["weight"].as_f64().context("边权重缺失")?;
        ensure!(
            w.is_finite()
                && w > 0.
                && !a.is_empty()
                && !b.is_empty()
                && a != b
                && row["directed"] == directed,
            "网络结构已变化，请重新映射边表"
        );
        ensure!(by_pair.insert((a, b), i).is_none(), "网络有重复边");
        incident.entry(a).or_default().push(Origin(0, i));
        incident.entry(b).or_default().push(Origin(0, i));
        pairs.push((a, b, w));
    }
    let mut g = Graph::from_weights(&pairs);
    g.control = control.clone();
    let vertices = g.terms.len();
    let edges = g.edges.len();
    let mut out = Frame::new(op.labels(), vec![])?;
    let mut details = json!({"nodes":vertices,"edges":edges,"directed":directed});
    let mut rows = match op.kind {
        "graph_position" if directed => {
            let mut outgoing = vec![vec![]; vertices];
            let mut incoming = vec![0usize; vertices];
            for &(a, b, w) in &g.edges {
                outgoing[a].push((b, w));
                incoming[b] += 1;
            }
            let ranks = metrics::page_rank(&outgoing);
            details["algorithm"] = json!("directed_weighted_pagerank");
            details["damping"] = json!(0.85);
            g.terms.iter().enumerate().map(|(i,t)|json!({"term":t,"degree":incoming[i]+outgoing[i].len(),"in_degree":incoming[i],"out_degree":outgoing[i].len(),"pagerank":round(ranks[i])})).collect::<Vec<_>>()
        }
        "graph_position" => {
            ensure!(
                vertices.saturating_mul(edges) <= 40_000_000,
                "全源最短路预计访问 {} 个节点与边的组合，请先筛选网络",
                vertices.saturating_mul(edges)
            );
            let cfg = AnalysisTuning::default();
            details["algorithm"] = json!("undirected_centrality");
            details["distances"] = metrics::audit(&g, &cfg);
            metrics::metrics(&g, &cfg)
        }
        "graph_partition" => {
            ensure!(
                !directed,
                "当前社区算法需要无向网络。请核对研究含义后从原边表明确构建无向网络。"
            );
            ensure!(
                vertices <= 10000 && edges <= 50000,
                "社群分析超过 1 万节点或 5 万边，请先筛选。"
            );
            let method: Community = serde_json::from_value(c["community_method"].clone())?;
            let cfg = AnalysisTuning::default();
            let mut extra = json!({});
            let rows = communities::detect(&g, method, &cfg, &mut extra);
            details["algorithm"] = json!(method);
            details["community"] = extra;
            details["unit"] = json!("vertex");
            rows.into_iter().map(|r|json!({"object_id":r["term"],"group_id":r["community_id"],"group_size":r["community_size"],"modularity":r["modularity"],"stability_ari":r["stability_ari"]})).collect()
        }
        "graph_backbone" => {
            let mut rows = paths::path(
                &g,
                if directed {
                    Backbone::DirectedCitationOrWeightedBackbone
                } else {
                    Backbone::CooccurrenceBackbone
                },
            );
            let cycle = rows
                .first()
                .is_some_and(|r| r["main_path_mode"] == "weighted_backbone");
            ensure!(
                !cycle || c["cycle_mode"] == "pagerank",
                "检测到有向环，无法计算有向无环图的最长路径。请修正边或明确改用 PageRank 排名。"
            );
            let name = if cycle {
                "cyclic_pagerank"
            } else if directed {
                "directed_longest_path"
            } else {
                "maximum_spanning_forest"
            };
            details["algorithm"] = name.into();
            details["cycle"] = cycle.into();
            if cycle {
                details["warning"] = "检测到有向环，按用户指定改用排名，结果不是路径。".into();
            }
            for r in &mut rows {
                r["main_path_mode"] = name.into();
                if cycle {
                    r["path_length"] = Value::Null;
                }
            }
            rows
        }
        _ => bail!("未知网络操作"),
    };
    control.check()?;
    for row in &mut rows {
        let origins = if let (Some(a), Some(b)) = (row["term_a"].as_str(), row["term_b"].as_str()) {
            vec![Origin(
                0,
                *by_pair.get(&(a, b)).context("找不到骨干边来源")?,
            )]
        } else {
            let t = row["term"]
                .as_str()
                .or_else(|| row["object_id"].as_str())
                .context("缺少顶点键")?;
            incident.remove(t).context("找不到顶点来源")?
        };
        for name in op.columns {
            if row.get(name).is_none() {
                row[*name] = Value::Null;
            }
        }
        out.push(row.take(), origins)?;
    }
    out.audit = details;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn path(directed: bool, cycle: bool, policy: &str) -> Result<Frame> {
        let mut rows = vec![
            json!({"a":"x","b":"z","w":7}),
            json!({"a":"y","b":"z","w":6}),
            json!({"a":"x","b":"y","w":"2"}),
        ];
        if cycle {
            rows.push(json!({"a":"z","b":"x","w":4}));
        }
        let input = Frame::from_rows(rows)?;
        let g = crate::frame::transform(
            "edge_graph",
            &json!({"from_field":"a","to_field":"b","weight_field":"w","direction":if directed{"directed"}else{"undirected"},"loop_mode":"reject","duplicate_mode":"sum"}),
            &input,
            None,
            &Default::default(),
        )?;
        let metrics =
            crate::frame::transform("graph_position", &json!({}), &g, None, &Default::default())?;
        assert_eq!(metrics.rows.len(), 3);
        if directed {
            assert_eq!(metrics.rows[0]["out_degree"], 2);
            assert!(metrics.rows[0]["betweenness"].is_null());
        } else {
            assert_eq!(g.rows.len(), 3);
            if cycle {
                assert_eq!(g.audit["duplicates"], 1);
                assert_eq!(g.origins[1], vec![Origin(0, 0), Origin(0, 3)]);
                assert_eq!(g.rows[1]["weight"], 11.);
            }
            let groups = crate::frame::transform(
                "graph_partition",
                &json!({"community_method":"greedy_modularity"}),
                &g,
                None,
                &Default::default(),
            )?;
            assert_eq!(groups.rows.len(), 3);
            assert_eq!(groups.rows[0]["object_id"], "x");
        }
        crate::frame::transform(
            "graph_backbone",
            &json!({"cycle_mode":policy}),
            &g,
            None,
            &Default::default(),
        )
    }
    #[test]
    fn edge_list_semantics_do_not_follow_input_order_or_fall_back_without_a_choice() -> Result<()> {
        assert_eq!(path(true, false, "reject")?.rows[1]["term"], "y");
        let fail = path(true, true, "reject").unwrap_err();
        assert!(fail.to_string().contains("有向环"));
        let scores = path(true, true, "pagerank")?;
        assert_eq!(scores.audit["algorithm"], "cyclic_pagerank");
        assert!(scores.rows[0]["path_length"].is_null());
        assert_eq!(path(false, true, "reject")?.rows.len(), 2);
        assert_eq!(
            path(false, false, "pagerank")?.audit["algorithm"],
            "maximum_spanning_forest"
        );
        Ok(())
    }
}
