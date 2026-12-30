//! Deliberately separate from scoring: an ordinary evaluation never refits.
//! Every trial uses the actual partition, space, K and iteration limit.
use super::*;
use crate::ClusterInfo;

pub(super) fn check(c: &Value) -> Result<()> {
    let n = integer(c, "stability_runs", 1, 32, "重启次数")?;
    integer(
        c,
        "evaluation_seed",
        0,
        u32::MAX as usize - (n - 1),
        "首个随机种子",
    )?;
    Ok(())
}

pub(super) fn run(
    op: &Operation,
    c: &Value,
    matrix: &Frame,
    members: &Frame,
    control: &RunControl,
) -> Result<Frame> {
    let data = handle(matrix)?;
    let previous = &members.audit;
    ensure!(
        previous["space_id"] == data.space,
        "稳定性检验需要同一份矩阵拟合的分组。固定分组或跨空间对照可用原空间评价或比较两份分组。"
    );
    let rule =
        CenterRule::named(text(previous, "algorithm")).context("请接入向量分组的原始成员表")?;
    let trials = integer(c, "stability_runs", 1, 32, "重启次数")?;
    let limit = integer(previous, "iteration_limit", 1, 1000, "原分组的迭代上限")?;
    let requested = integer(previous, "requested_k", 1, 32, "原分组的期望组数")?;
    let order = align(matrix, members)?;
    let mut labels = Vec::new();
    let mut origins = Vec::new();
    let mut codes = BTreeMap::new();
    for (i, &j) in order.iter().enumerate() {
        check_step(control, i)?;
        let label = &members.rows[j]["group_id"];
        ensure!(
            label.is_null() == data.vectors.rows[i].is_empty(),
            "原分组的有效对象和矩阵不符"
        );
        if !label.is_null() {
            labels.push(numbered(&mut codes, label)?);
            origins.extend([Origin(0, i), Origin(1, j)]);
        }
    }
    ensure!(
        codes.len() >= 2 && codes.len() < labels.len() && previous["actual_k"] == codes.len(),
        "稳定性检验需至少两个有效组，且组数须小于有效对象数。请检查期望组数、重复向量和零向量。"
    );
    let nnz = data.vectors.rows.iter().map(Vec::len).sum::<usize>();
    let work = [trials, requested, limit]
        .into_iter()
        .fold(nnz, usize::saturating_mul);
    ensure!(
        work <= 2_000_000_000 && origins.len().saturating_mul(trials) <= 2_000_000,
        "重启次数与数据量乘积较高。请减少重启次数、迭代次数或对象范围。"
    );
    control.check_memory_now()?;
    let reference = ClusterInfo {
        method: rule.name(),
        requested,
        groups: codes.len(),
        zero_rows: matrix.rows.len() - labels.len(),
        iterations: previous["iterations"].as_u64().unwrap_or_default() as usize,
        converged: previous["converged"] == true,
    };
    let cfg = AnalysisTuning {
        stability_runs: trials,
        evaluation_seed: c["evaluation_seed"]
            .as_u64()
            .context("请填写首个随机种子")? as u32,
        document_iterations: limit,
        ..Default::default()
    };
    let mut result = Frame::new(op.labels(), vec![])?;
    let mut audit = json!({
        "algorithm":rule.name(),"reference_seed":previous["seed"],"start_mode":previous["start_mode"],
        "iteration_limit":limit,"space_id":data.space,"unit":data.unit,"dimensions":data.vectors.width,
        "eligible":labels.len(),"excluded_count":reference.zero_rows,"exclusions":{"zero_vector":reference.zero_rows},
        "interpretation":"每次只变更第一个中心。调整兰德指数比较同一批对象的两份分组，不要求组号相同。"
    });
    let mut starts = HashSet::new();
    let mut same = 0;
    for (i, mut row) in
        crate::evaluation::stability(&mut audit, &data.vectors, &labels, &reference, &cfg)?
            .into_iter()
            .enumerate()
    {
        control.check()?;
        let first = row["first_row"]
            .as_u64()
            .and_then(|r| r.checked_sub(1))
            .and_then(|i| matrix.rows.get(i as usize))
            .context("无法定位本次的初始对象")?;
        let id = text(first, "object_id");
        starts.insert(id);
        same += usize::from(previous["first_object"] == id);
        row["first_object"] = json!(id);
        row["trial"] = json!(i + 1);
        row["objects"] = json!(labels.len());
        row["reference_groups"] = json!(codes.len());
        row["algorithm"] = json!(rule.name());
        row["space_id"] = json!(data.space);
        result.push(row, origins.clone())?;
    }
    audit["reference_first_object"] = previous["first_object"].clone();
    audit["distinct_starts"] = starts.len().into();
    audit["repeated_reference"] = same.into();
    audit["order_field"] = matrix.audit["order_field"].clone();
    result.audit = audit;
    Ok(result)
}
