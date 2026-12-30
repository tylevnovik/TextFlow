//! Count fixed document memberships by institution. Splitting, canonical
//! names, duplicate handling and fractional credit share the text kernel.
use super::*;
use crate::institutions::{Affiliations, Contribution};
use std::sync::Arc;

pub(in crate::frame::object) fn check(
    c: &Value,
    left: &Frame,
    right: Option<&Frame>,
) -> Result<Affiliations> {
    left.require("object_id")?;
    left.require("group_id")?;
    let meta = right.context("请连接一篇一行的文档字段表")?;
    let keys = [
        text(c, "id_field"),
        text(c, "institution_field"),
        text(c, "year_field"),
    ];
    ensure!(
        matches!(text(c, "match_policy"), "exact" | "intersection"),
        "请指定文档编号匹配范围"
    );
    ensure!(
        matches!(text(c, "time_scope"), "all" | "year"),
        "请指定按年还是跨年汇总"
    );
    ensure!(
        matches!(text(c, "missing_policy"), "reject" | "exclude"),
        "请明确缺失字段的处理方式"
    );
    let mut selected = HashSet::new();
    for &key in keys
        .iter()
        .take(if c["time_scope"] == "year" { 3 } else { 2 })
    {
        meta.require(key)?;
        ensure!(selected.insert(key), "编号、机构和年份需要使用不同的列");
    }
    let mode = serde_json::from_value(c["counting"].clone()).context("请选择机构计数方式")?;
    Affiliations::new(mode, text(c, "delimiters"), text(c, "aliases"))
}

#[derive(Default)]
struct Cell {
    support: Contribution,
    origins: Vec<Origin>,
}

pub(super) fn run(
    op: &Operation,
    c: &Value,
    t: &Frame,
    meta: &Frame,
    control: &RunControl,
) -> Result<Frame> {
    let mut affiliations = check(c, t, Some(meta))?;
    ensure!(
        t.audit["unit"] == "document",
        "这里只能按文档统计。请核对成员表的对象单位，不能把词项、句子或网络顶点当作文档。"
    );
    let mut metadata = metadata_index(c, meta, control)?;
    let exact = c["match_policy"] == "exact";
    let strict = c["missing_policy"] == "reject";
    let yearly = c["time_scope"] == "year";
    let (mut missing_key, mut no_group, mut no_org, mut no_year, mut matched, mut reordered) =
        (0, 0, 0, 0, 0, 0);
    let mut cells = BTreeMap::<(Arc<str>, Option<i64>, Arc<str>), Cell>::new();
    let mut groups = BTreeMap::<(Option<i64>, Arc<str>), usize>::new();
    let mut credits = BTreeMap::<(Arc<str>, Option<i64>), f64>::new();
    let mut seen = HashSet::new();
    let mut links = 0;
    for (i, member) in t.rows.iter().enumerate() {
        check_step(control, i)?;
        let doc = id(&member["object_id"])?;
        ensure!(
            seen.insert(doc.clone()),
            "成员表中同一篇文档有多行，请先明确唯一归属。"
        );
        let Some(j) = metadata.remove(&doc) else {
            ensure!(
                !exact,
                "成员表编号「{doc}」缺少文档字段。请核对编号或明确选择取交集。"
            );
            missing_key += 1;
            continue;
        };
        reordered += usize::from(i != j);
        if member["group_id"].is_null() {
            no_group += 1;
            continue;
        }
        let group: Arc<str> = id(&member["group_id"])?.into();
        let row = &meta.rows[j];
        let year = if yearly {
            let value = &row[text(c, "year_field")];
            let year = textflow_files::value_text(value)
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|v| (1..=9999).contains(v));
            if year.is_none() {
                ensure!(
                    !strict,
                    "编号「{doc}」的年份为空或不是 1 至 9999 的整数。请核对年份列或明确排除缺值。"
                );
                no_year += 1;
                continue;
            }
            year
        } else {
            None
        };
        let name = &row[text(c, "institution_field")];
        ensure!(
            name.is_string() || name.is_null(),
            "编号「{doc}」的机构必须是文本，多个机构请用分隔符区分。"
        );
        let name = name.as_str().unwrap_or("").trim();
        ensure!(
            name.len() <= 65536,
            "编号「{doc}」的机构字段超过 64 KiB，请先拆分或整理。"
        );
        let start = links;
        affiliations.credit(&Arc::from(name), |org, weight| {
            links += 1;
            if links > MAX_CELLS / 2 || cells.len() > crate::frame::MAX_ROWS {
                return;
            }
            *credits.entry((org.clone(), year)).or_default() += weight;
            let entry = cells.entry((org, year, group.clone())).or_default();
            entry.support.add(weight);
            entry.origins.extend([Origin(0, i), Origin(1, j)]);
        });
        ensure!(
            links <= MAX_CELLS / 2,
            "机构贡献明细超过 200 万条，请先筛选文档。"
        );
        ensure!(
            cells.len() <= crate::frame::MAX_ROWS,
            "机构分组结果超过 10 万行，请先筛选文档。"
        );
        if links == start {
            ensure!(
                !strict,
                "编号「{doc}」没有有效的机构。请补充信息或明确排除缺值。"
            );
            no_org += 1;
            continue;
        }
        *groups.entry((year, group)).or_default() += 1;
        matched += 1;
    }
    ensure!(
        !exact || metadata.is_empty(),
        "有 {} 篇文档没有对应成员。请核对编号或明确选择取交集。",
        metadata.len()
    );
    let mut out = Frame::new(op.labels(), vec![])?;
    let mut sum = 0.;
    for (i, ((org, year, group), cell)) in cells.into_iter().enumerate() {
        check_step(control, i)?;
        let support = cell.support;
        let total = credits[&(org.clone(), year)];
        let n = groups[&(year, group.clone())];
        sum += support.credit;
        out.push(
            json!({
                "institution":org,"year":year,"group_id":group,"counting":c["counting"],
                "document_count":support.documents,"credited_documents":support.credit,
                "institution_credit":total,"institution_share":support.credit/total,
                "group_documents":n,"group_coverage":support.documents as f64/n as f64
            }),
            cell.origins,
        )?;
    }
    out.audit = json!({"algorithm":"fixed_document_memberships","model_fits":0,"unit":"document","counting":c["counting"],"time_scope":c["time_scope"],
        "match_policy":c["match_policy"],"eligible":matched,"members":t.rows.len(),"metadata":meta.rows.len(),
        "excluded_count":t.rows.len()-matched,"exclusions":{"missing_key":missing_key,"unassigned":no_group,"missing_year":no_year,"missing_institution":no_org},
        "unused_metadata":metadata.len(),"realigned":reordered,"credits":sum,"links":links,
        "interpretation":"机构内占比按计入篇数计算。组内覆盖率按有机构信息的不同文档计算，多机构的覆盖率可能合计超过 100%。"});
    Ok(out)
}
