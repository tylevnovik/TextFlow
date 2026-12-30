//! Exact neighbours of the nonzero rows of an L2-normalized matrix. A single
//! axis-sized scratch row and bounded per-object lists replace an n² matrix.
use super::*;
use crate::features::spherical::dot;
use crate::frame::MAX_ROWS;

const WORK_LIMIT: u64 = 500_000_000;
pub(super) fn check(c: &Value) -> Result<()> {
    integer(c, "neighbors", 1, 200, "每个对象的近邻数")?;
    ensure!(
        number(&c["min_cosine"]).is_some_and(|v| (-1.0..=1.0).contains(&v)),
        "最低余弦相似度应为 -1 到 1 之间的数"
    );
    match text(c, "neighbor_mode") {
        "single" => ensure!(
            !text(c, "query_object").is_empty(),
            "请填写要查询的对象编号"
        ),
        "outgoing" | "mutual" | "union" => (),
        _ => bail!("请选择单个查询、逐个列出、互选或合并"),
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Hit {
    score: f64,
    index: usize,
}

fn insert(best: &mut Vec<Hit>, k: usize, hit: Hit, ids: &[&str]) {
    // A matrix can carry an explicit clustering order. Equal neighbours
    // always use text IDs, independent of the clustering initialization.
    let before = |old: &Hit| {
        old.score > hit.score || old.score == hit.score && ids[old.index] < ids[hit.index]
    };
    if best.len() == k && before(&best[k - 1]) {
        return;
    }
    let offset = best.partition_point(before);
    if best.len() == k {
        best.pop();
    }
    best.insert(offset, hit);
}

pub(super) fn run(op: &Operation, c: &Value, t: &Frame, control: &RunControl) -> Result<Frame> {
    let data = handle(t)?;
    let rows = &data.vectors.rows;
    let mode = text(c, "neighbor_mode");
    let minimum = number(&c["min_cosine"]).context("缺少最低相似度")?;
    let requested = integer(c, "neighbors", 1, 200, "每个对象的近邻数")?;
    let ids = t
        .rows
        .iter()
        .map(|r| text(r, "object_id"))
        .collect::<Vec<_>>();
    let nonzero = rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| (!r.is_empty()).then_some(i))
        .collect::<Vec<_>>();
    let n = nonzero.len();
    let query = if mode == "single" {
        let key = text(c, "query_object");
        let i = t
            .rows
            .iter()
            .position(|r| r["object_id"] == key)
            .context("找不到这个对象编号，请核对大小写和原始编号")?;
        ensure!(!rows[i].is_empty(), "选中对象是零向量，无法计算余弦相似度");
        Some(i)
    } else {
        None
    };
    let k = requested.min(n.saturating_sub(1));
    let queries = if query.is_some() { 1 } else { n };
    ensure!(
        queries.saturating_mul(k) <= MAX_ROWS,
        "共 {queries} 个查询，每个最多 {k} 个近邻，候选超过 10 万条。请减少近邻数或改为单个查询"
    );
    let nnz = rows.iter().map(|v| v.len() as u64).sum::<u64>();
    ensure!(
        nnz.saturating_mul(queries as u64) <= WORK_LIMIT,
        "共 {n} 个非零对象、{nnz} 个非零分量。精确比较超过 5 亿次乘加的预算，请先筛选对象或改为单个查询"
    );
    control.check_memory_now()?;
    let mut dense = vec![0.; data.vectors.width];
    let mut neighbors: Vec<Vec<Hit>> = vec![Vec::new(); rows.len()];
    let mut pairs = 0usize;
    let mut qualified = 0usize;
    let mut work = 0usize;
    for (p, &i) in nonzero.iter().enumerate() {
        if query.is_some_and(|idx| idx != i) {
            continue;
        }
        control.check()?;
        for &(f, x) in &rows[i] {
            dense[f] = x;
        }
        let next = if query.is_some() { 0 } else { p + 1 };
        for &j in &nonzero[next..] {
            if i == j {
                continue;
            }
            work += rows[j].len();
            if work >= 32_768 {
                work = 0;
                control.check()?;
            }
            let score = dot(&rows[j], &dense).clamp(-1., 1.);
            pairs += 1;
            if score < minimum {
                continue;
            }
            qualified += 1;
            insert(&mut neighbors[i], k, Hit { score, index: j }, &ids);
            if query.is_none() {
                insert(&mut neighbors[j], k, Hit { score, index: i }, &ids);
            }
        }
        for &(f, _) in &rows[i] {
            dense[f] = 0.;
        }
    }
    let unordered = matches!(mode, "mutual" | "union");
    let mut result = Frame::new(op.labels(), vec![])?;
    let mut matched = vec![false; rows.len()];
    for &i in &nonzero {
        for (rank, hit) in neighbors[i].iter().enumerate() {
            check_step(control, result.rows.len())?;
            let j = hit.index;
            let reverse = neighbors[j]
                .iter()
                .position(|h| h.index == i)
                .map(|v| v + 1);
            if (mode == "mutual" && reverse.is_none())
                || (unordered && reverse.is_some() && ids[i] > ids[j])
            {
                continue;
            }
            // A one-way pair in a union can be selected only by the larger ID.
            // Keep a canonical order, swapping the two *ranks* as well.
            let (a, b, rank_a, rank_b) = if unordered && ids[i] > ids[j] {
                (j, i, reverse, Some(rank + 1))
            } else {
                (i, j, Some(rank + 1), reverse)
            };
            result.push(
                json!({
                    "source":t.rows[a]["object_id"],"target":t.rows[b]["object_id"],
                    "similarity":hit.score, "neighbor_rank":rank_a, "reverse_rank":rank_b,
                    "direction":if unordered {"undirected"} else {"directed"},
                    "unit":data.unit,"space_id":data.space
                }),
                vec![Origin(0, a), Origin(0, b)],
            )?;
            matched[i] = true;
            matched[j] = true;
        }
    }
    let lost = rows.len() - n;
    let selected = neighbors.iter().map(Vec::len).sum::<usize>();
    let uncovered = nonzero
        .iter()
        .filter(|&&i| query.is_none_or(|idx| idx == i) && !matched[i])
        .count();
    let rejected_by_limit = qualified * if query.is_some() { 1 } else { 2 } - selected;
    result.audit = json!({
        "algorithm":"exact_cosine","similarity_method":"cosine","unit":data.unit,"space_id":data.space,
        "dimensions":data.vectors.width, "weighting":t.audit["weighting"], "eligible":n,
        "exclusions":{"zero_vector":lost}, "excluded_count":lost,"queries":queries,
        "comparisons":pairs, "qualified_pairs":qualified,"selected_neighbors":selected, "output_edges":result.rows.len(),
        "not_selected":rejected_by_limit, "unlinked_queries":uncovered,
        "neighbor_mode":mode,"requested_k":requested,"min_cosine":minimum,
        "tie_break":"object_id_ascending",
        "interpretation":"以原空间的余弦相似度排序。同分时按对象编号升序，排除自身和零向量。箭头表示入选近邻的方向。"
    });
    Ok(result)
}
