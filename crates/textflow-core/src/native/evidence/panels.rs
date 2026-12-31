//! Re-open a layout against its recorded parent slots in one transaction.
//! Never look up the live workflow, a similarly named table or an older run.
use super::*;
use crate::model::Progress;
use textflow_files::{PanelComposition, ReportPanel, Sheet, figure::Screen};

pub(in crate::native) fn archived_page(
    db: &Connection,
    run: &Value,
    key: &str,
    control: &RunControl,
) -> Result<(PanelComposition, Value)> {
    control.check()?;
    let layout = header(run, key).context("原运行未保存该组合报告")?;
    ensure!(
        result_base(key) == "report_panels"
            && layout["row_count"]
                .as_u64()
                .is_some_and(|n| (1..=ReportPanel::MAX as u64).contains(&n)),
        "请选择包含 1 至 8 张图的组合报告"
    );
    let panels = data(db, run, key)?;
    let mut page = PanelComposition::new(&Sheet::json(key, key, &panels)?)?;
    let (keys, map) = links(db, run, layout)?;
    ensure!(keys.len() == panels.len(), "组合图与归档的输入数量不符");
    for (i, origins) in map.iter().enumerate() {
        control.check()?;
        let src = page.next_source().context("归档缺少图表来源")?;
        let slot = keys
            .iter()
            .position(|k| k == src)
            .context("图表未接入所选组合报告")?;
        let source = header(run, src).context("未取得面板的图表产物")?;
        ensure!(
            origins.len() <= 4096
                && source["row_count"] == origins.len()
                && origins
                    .iter()
                    .enumerate()
                    .all(|(j, &Origin(s, n))| s as usize == slot && j == n),
            "第 {} 张图与记录的来源行不符",
            i + 1
        );
        let rows = data(db, run, src)?;
        page.add(&Sheet::json(&keys[slot], &keys[slot], &rows)?)?;
    }
    let mut receipt = json!({
        "run_id":run["run_id"],"result_key":key,"artifact_id":layout["artifact_id"],
        "title":panels[0]["section"], "scale":panels[0]["scale_summary"],
        "count":panels.len(), "width_mm":panels[0]["page_width_mm"],
        "partial":run["status"]=="partial"
    });
    receipt["digest"] = store::digest(&Value::Array(panels))?.into();
    Ok((page, receipt))
}

pub(crate) fn preview(
    source: &ProjectSource,
    p: &Value,
    control: &RunControl,
    emit: &mut dyn FnMut(Progress),
) -> Result<(Value, Screen)> {
    let mut task = Task::start(control, emit);
    task.step(0.04, "核对组合图与原运行")?;
    let meta = repository::file(&store::child(source.root(), "project.json")?)?;
    ensure!(
        meta["id"] == p["project_id"],
        "当前项目已切换，请重新选择组合图"
    );
    let run = find_run(&meta, field(p, "run_id"))?;
    let key = field(p, "result_key");
    let a = header(run, key).context("运行未保存这份组合报告")?;
    ensure!(
        a["artifact_id"].is_string() && a["artifact_id"] == p["artifact_id"],
        "组合图与所选运行不一致"
    );
    let mut db = source.db()?;
    let tx = db.transaction()?;
    task.step(0.12, "核对每张图的来源与完整数据")?;
    let (page, receipt) = archived_page(&tx, run, key, control)?;
    task.step(0.68, "排版标题、图注和坐标")?;
    let figure = page.finish()?;
    task.step(0.78, "绘制整图预览")?;
    let image = figure.screen()?;
    task.step(0.99, "组合图已就绪")?;
    Ok((receipt, image))
}
