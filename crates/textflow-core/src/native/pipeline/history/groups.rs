//! The membership of a summary is determined within its producer instance.
//! Labels can be edited or repeated. Numeric IDs can repeat between fits.
use super::{Plan, Table};
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;
use textflow_compute::{Tables, frame::Origin, result_key};

pub(in crate::native::pipeline) fn attach(
    plan: &Plan,
    rows: &Tables,
    archive: &mut [Table],
    control: &textflow_compute::RunControl,
) -> Result<()> {
    let index = archive
        .iter()
        .enumerate()
        .map(|(i, t)| (t.key.clone(), (i, t.count)))
        .collect::<HashMap<_, _>>();
    for node in plan.ordered() {
        let (summary, parent, field) = match node.node_type.as_str() {
            "document_clustering" => (
                "document_group_summary",
                plan.result_key(node, "document_cluster_table"),
                "cluster_id",
            ),
            "topic_modeling" => (
                "topic_summary_table",
                plan.result_key(node, "document_topic_table"),
                "topic_id",
            ),
            "institution_topic_analysis" => (
                "institution_group_summary",
                result_key("filtered_documents", plan.stream_of(node)),
                "topic_id",
            ),
            _ => continue,
        };
        let key = plan.result_key(node, summary);
        let (Some(&(i, count)), Some(&(_, n))) = (index.get(&key), index.get(&parent)) else {
            continue;
        };
        if count == 0 || n == 0 {
            continue;
        }
        let (total, values) = rows.view(&key, 32)?;
        ensure!(
            total == count && values.len() == count,
            "无法核对「{key}」的组数"
        );
        let mut ids = [None; 32];
        let mut links = 0;
        let mut origins = Vec::with_capacity(count);
        for (pos, row) in values.iter().enumerate() {
            let id = row[field].as_u64().context("分组缺少编号")? as usize;
            let slot = ids.get_mut(id).context("分组编号超出范围")?;
            ensure!(slot.replace(pos).is_none(), "同一结果中的分组编号重复");
            let members = row["document_count"].as_u64().context("分组缺少文档数")? as usize;
            // Do not allocate a larger index than an evidence query accepts.
            links += members;
            if links > crate::native::evidence::MAX_LINKS {
                break;
            }
            origins.push(Vec::with_capacity(members));
        }
        if origins.len() != count {
            continue;
        }
        let mut push = |row: usize, id: usize| -> Result<()> {
            let pos = ids
                .get(id)
                .copied()
                .flatten()
                .context("成员没有对应的分组")?;
            origins[pos].push(Origin(0, row));
            Ok(())
        };
        if summary == "institution_group_summary" {
            let masks = rows
                .group_masks(&key)
                .context("机构分组没有相应的文档记录")?;
            ensure!(masks.len() == n, "机构分组和文档来源数量不符");
            for (j, &mask) in masks.iter().enumerate() {
                if j % 4096 == 0 {
                    control.check()?;
                }
                let mut rest = mask;
                while rest != 0 {
                    push(j, rest.trailing_zeros() as usize)?;
                    rest &= rest - 1;
                }
            }
        } else {
            let stream = rows
                .group_rows(&parent)
                .context("文档成员表缺少对应的来源")?;
            for (j, id) in stream.enumerate() {
                if j % 4096 == 0 {
                    control.check()?;
                }
                ensure!(j < n, "成员行超过已保存的行数");
                push(j, id)?;
            }
        }
        ensure!(
            origins
                .iter()
                .zip(&values)
                .all(|(members, row)| row["document_count"] == members.len()),
            "「{key}」各组文档数与成员记录不相符"
        );
        archive[i].attach(&[parent], &origins)?;
    }
    Ok(())
}
