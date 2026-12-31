//! Preview table coverage and privacy before asking the worker to publish.
use super::*;
mod subsets;
use subsets::Subsets;
use textflow_core::export::{
    Inventory, QuickScope, Table, chart_limit, check_current_chart, images_only, is_audit,
    quick_scope, quick_tables,
};

const FORMATS: [(&str, &str); 6] = [
    ("xlsx", "Excel 工作簿  ·  XLSX"),
    ("csv", "独立数据表  ·  CSV"),
    ("png", "批量报告图  ·  PNG"),
    ("html", "分析报告  ·  HTML"),
    ("svg", "批量矢量图  ·  SVG"),
    ("json", "统计数据  ·  JSON"),
];

fn value<'a>(items: &'a [Item], key: &str) -> &'a str {
    items.iter().find(|i| i.key == key).map_or("", |i| &i.value)
}

fn checked(items: &[Item]) -> Vec<&'static str> {
    FORMATS
        .iter()
        .filter_map(|(key, _)| (value(items, key) == "true").then_some(*key))
        .collect()
}

fn enabled(v: &Value) -> anyhow::Result<Vec<&'static str>> {
    let result = FORMATS
        .iter()
        .filter(|(key, _)| !subsets::choosing(field(v, "scope")) || !subsets::non_tabular(key))
        .filter_map(|(key, _)| (v[key] == true).then_some(*key))
        .collect::<Vec<_>>();
    anyhow::ensure!(!result.is_empty(), "请至少选择一种格式");
    Ok(result)
}

fn estimate(tables: &[&Table], formats: &[&str]) -> String {
    if formats.is_empty() {
        return "请选择至少一种格式".into();
    }
    let images = if formats.contains(&"png") || formats.contains(&"svg") {
        tables.iter().map(|t| chart_limit(&t.key)).sum::<usize>()
    } else {
        0
    };
    let count = formats
        .iter()
        .map(|ext| match *ext {
            "csv" => tables.len(),
            "png" | "svg" => images,
            _ => 1,
        })
        .sum::<usize>();
    if count == 0 {
        "没有可绘图的数据，请选其他格式".into()
    } else if images > 0 {
        format!("预计至多 {count} 个文件")
    } else if formats.contains(&"png") || formats.contains(&"svg") {
        format!("预计 {count} 个文件，没有可绘图的数据")
    } else {
        format!("预计 {count} 个文件")
    }
}

fn list<'a>(tables: impl IntoIterator<Item = &'a Table>) -> String {
    let cells = tables
        .into_iter()
        .map(|t| format!("{} {} 行", t.label, t.rows))
        .collect::<Vec<_>>();
    if cells.is_empty() {
        "无".into()
    } else {
        cells.join("、")
    }
}

fn data_format(ext: &str) -> Option<&'static str> {
    match ext {
        "csv" => Some("CSV"),
        "xlsx" => Some("Excel"),
        "json" => Some("JSON"),
        _ => None,
    }
}

// Report only formats that actually include the complete active table. A
// filtered grid may hold just a preview, so never count its visible rows.
fn filter_notice(filtered: bool, current: Option<&Table>, formats: &[&str]) -> String {
    let Some(table) = current.filter(|_| filtered) else {
        return String::new();
    };
    let names = formats
        .iter()
        .filter_map(|ext| data_format(ext))
        .collect::<Vec<_>>();
    if names.is_empty() {
        return String::new();
    }
    format!(
        "搜索和筛选只影响显示，{} 导出当前表全部 {} 行。\n",
        names.join("、"),
        table.rows
    )
}

fn breakdown(all: &[Table], selected: &[&Table], formats: &[&str]) -> String {
    let images_only = images_only(formats);
    let candidates = selected
        .iter()
        .copied()
        .filter(|t| !images_only || chart_limit(&t.key) > 0)
        .collect::<Vec<_>>();
    let excluded = all
        .iter()
        .filter(|t| !candidates.iter().any(|s| s.key == t.key));
    let mut lines = vec![
        format!(
            "{} · {}",
            if images_only {
                "可出报告图"
            } else {
                "包含"
            },
            list(candidates.iter().copied())
        ),
        format!("排除 · {}", list(excluded)),
    ];
    if formats.contains(&"html") {
        lines.push("HTML 每表预览前 12 行。内嵌图按所选整表统计，预览外的逐篇标签用行号或通用名称代替。请核对项目名和汇总标签。".into());
    }
    if images_only {
        lines.push("只保存图片，数据不足时跳过。需要表格请勾选 CSV 或 Excel。".into());
    } else if formats.contains(&"png") || formats.contains(&"svg") {
        lines.push(format!(
            "可出报告图 · {}。数据不足时跳过，不采用屏幕上的中心词和筛选。",
            list(selected.iter().copied().filter(|t| chart_limit(&t.key) > 0))
        ));
    }
    if formats.contains(&"png") || formats.contains(&"svg") {
        lines.push("批量图片按所选整表作图，图中可能含预览外的文档编号、标题或机构名。".into());
    }
    if candidates.iter().any(|t| is_classification(&t.key)) {
        lines.push(CLASSIFICATION_NOTE.into());
    }
    lines.push(
        "使用完整结果，不应用搜索、筛选、排序或显示行数限制。文件放在项目的 exports 目录。".into(),
    );
    lines.join("\n")
}

const CLASSIFICATION_NOTE: &str =
    "分类表保留模型原始判断，不应用“只看待确认”。人工改判和理由请用“导出复核”。";

fn is_classification(key: &str) -> bool {
    textflow_core::semantic::classification_column(textflow_core::result_base(key)).is_some()
}

fn quick_preview(
    items: &[Item],
    active: &str,
    counts: &Value,
    all: &[Table],
    keywords: u64,
    documents: u64,
    filtered: bool,
) -> (String, String) {
    let scope = match quick_scope(value(items, "scope"), active) {
        Ok(v) => v,
        Err(e) => return (e.to_string(), String::new()),
    };
    let tables = quick_tables(counts, keywords, scope);
    let selected = tables.iter().collect::<Vec<_>>();
    let formats = checked(items);
    let mut details = breakdown(all, &selected, &formats);
    if let QuickScope::Current(key) = scope
        && let Err(error) = check_current_chart(&formats, key)
    {
        return (error.to_string(), details);
    }
    let warning = match scope {
        _ if images_only(&formats) => "仅保存报告图。分享前请检查图中文字和数据。".into(),
        QuickScope::Full => format!(
            "逐篇分词 {} 行，规则命中 {} 行。{}，分享前核对明细。",
            counts["filtered_documents"].as_u64().unwrap_or_default(),
            counts["audit_table"].as_u64().unwrap_or_default(),
            if formats.contains(&"json") {
                "JSON 含完整参数，可能含机构别名、词形例外和原文样本"
            } else {
                "保留参数请勾选 JSON"
            },
        ),
        QuickScope::Summary => {
            let excluded = counts["keyword_result"]
                .as_u64()
                .unwrap_or_default()
                .saturating_sub(keywords);
            if excluded > 0 && keywords > 0 {
                details.push_str(&format!(
                    "\n关键词仅保留项目汇总，排除逐篇关键词 {excluded} 行。"
                ));
            }
            "排除逐篇记录和机构明细。分享前仍请检查敏感词。".into()
        }
        QuickScope::Current("term_document_table") => {
            "含文档编号、标题和来源，分享前请核对。".into()
        }
        QuickScope::Current("filtered_documents") => {
            "逐篇词项可能还原原文片段，分享前请核对。".into()
        }
        QuickScope::Current("audit_table") => "规则命中记录可能含原文片段，分享前请核对。".into(),
        QuickScope::Current("keyword_result") => "含逐篇关键词和文档编号，分享前请核对。".into(),
        QuickScope::Current(k) if !QuickScope::Summary.includes(k) => {
            "可能含文档信息或机构名，分享前请核对。".into()
        }
        QuickScope::Current(_) => "不含逐篇记录或规则命中，分享前仍请检查敏感词。".into(),
    };
    // Summary can omit the current table or keep only project keywords.
    let current = tables
        .iter()
        .find(|t| t.key == active && counts[active].as_u64() == Some(t.rows));
    let notice = filter_notice(filtered, current, &formats);
    let size = if images_only(&formats) {
        "仅报告图".into()
    } else if let Some(t) = current
        && matches!(scope, QuickScope::Current(_))
        && !notice.is_empty()
    {
        t.label.clone()
    } else if matches!(scope, QuickScope::Current(_)) {
        list(selected.iter().copied())
    } else {
        format!("{} 张表", tables.len())
    };
    let files = estimate(&selected, &formats);
    (
        format!("快速统计 · {documents} 篇 · {size} · {files}\n{notice}{warning}"),
        details,
    )
}

struct ProjectPreview {
    inventory: Inventory,
    active: String,
    filtered: bool,
    rebuild: bool,
    run: String,
}

impl ProjectPreview {
    fn render(&self, items: &[Item]) -> (String, String) {
        let scope = value(items, "scope");
        let only = scope == "current";
        let formats = checked(items);
        let audit = !only && value(items, "include_audit") == "true";
        let active = self.inventory.tables.iter().find(|t| t.key == self.active);
        let origin = self.inventory.needs_rebuild(&formats, &self.active);
        let automatic = scope == "include" && origin;
        let regenerate = self.rebuild
            || only
            || (scope == "include"
                && (automatic || audit || value(items, "from_snapshot") == "true"));
        let current = active.map_or_else(
            || self.run.clone(),
            |t| format!("当前表 · {} {} 行", t.label, t.rows),
        );
        if scope != "original"
            && let Err(error) = check_current_chart(&formats, &self.active)
        {
            return (error.to_string(), current);
        }
        if regenerate {
            let tables = match self.inventory.select(&self.active, only, audit) {
                Ok(tables) => tables,
                Err(e) => return (e.to_string(), current),
            };
            let mut details = breakdown(&self.inventory.tables, &tables, &formats);
            if formats.contains(&"html") {
                details.push_str("\n重建 HTML 会保留整次运行的方法说明，即使仅选当前表。请核对检索词、分组名和自定义名称。");
            }
            let operation = if only {
                "仅当前表"
            } else if automatic && active.is_some() {
                "自动重建，含当前表"
            } else {
                "从运行记录重建"
            };
            let warning = if images_only(&formats) && active.is_some() {
                "仅保存报告图，当前表无法出图时会停止导出。"
            } else if tables.iter().any(|t| is_audit(&t.key)) {
                "含逐篇词项或规则明细，分享前请核对原文。"
            } else {
                "部分表可能含标题、原文片段或机构名。"
            };
            let size = if images_only(&formats) {
                "仅图片".into()
            } else {
                format!("{} 张表", tables.len())
            };
            let notice = filter_notice(self.filtered, active, &formats);
            return (
                format!(
                    "{current} · {operation} · {size} · {}\n{notice}{warning}",
                    estimate(&tables, &formats)
                ),
                format!("{}\n{details}", self.run),
            );
        }
        let mut lines = vec![self.run.clone()];
        if !self.inventory.has_output_checksums {
            lines.push(
                "旧记录没有文件摘要，无法核验原件内容。建议从已保存的数据表重新生成。".into(),
            );
        }
        if self
            .inventory
            .tables
            .iter()
            .any(|t| is_classification(&t.key))
        {
            lines.push(CLASSIFICATION_NOTE.into());
        }
        let mut missing = vec![];
        let mut included = vec![];
        let mut unknown = false;
        let mut total = 0;
        for ext in &formats {
            let files = self.inventory.published_files(ext);
            total += files;
            let label = ext.to_uppercase();
            if files == 0 {
                missing.push(label.clone());
                lines.push(format!("{label} · 无已保存文件"));
                continue;
            }
            let Some(keys) = self.inventory.published_keys(ext) else {
                unknown = true;
                lines.push(format!(
                    "{label} · 旧记录没有表清单，无法核对包含或排除的表。"
                ));
                continue;
            };
            if !self.active.is_empty() && !keys.contains(&self.active) {
                missing.push(label.clone());
            } else if keys.contains(&self.active) {
                included.push(*ext);
            }
            let selected = self
                .inventory
                .tables
                .iter()
                .filter(|t| keys.contains(&t.key))
                .collect::<Vec<_>>();
            lines.push(format!(
                "{label} · {files} 个文件 · {}\n排除 · {}",
                list(selected),
                list(
                    self.inventory
                        .tables
                        .iter()
                        .filter(|t| !keys.contains(&t.key))
                )
            ));
        }
        let warning = if formats.is_empty() {
            "请至少选择一种格式。".to_owned()
        } else if !missing.is_empty() {
            let issue = if self.active.is_empty() {
                "没有原文件"
            } else {
                "缺少当前表或相应文件"
            };
            format!("注意，{} {issue}。", missing.join("、"))
        } else if unknown {
            "旧记录无法核对是否包含当前表，建议重建。".to_owned()
        } else {
            "请核对表清单及逐篇内容后再分享。".to_owned()
        };
        lines.push(
            "原样复制所选格式，保留原格式设置。HTML 为预览，PNG 和 SVG 为已生成的报告图。".into(),
        );
        if formats.contains(&"html") {
            lines.push("原 HTML 可能在图中保留预览外的文档编号和标题。需要隐藏这些标签时，请从运行记录重建。".into());
        }
        if formats.contains(&"png") || formats.contains(&"svg") {
            lines.push("原图可能含文档编号、标题或机构名，请核对后再分享。".into());
        }
        let notice = filter_notice(self.filtered, active, &included);
        (
            format!("{current} · 按原流程复制 {total} 个文件\n{notice}{warning}"),
            lines.join("\n"),
        )
    }
}

impl Studio {
    pub(super) fn export_view_filtered(&self) -> bool {
        match self.page {
            Page::History if self.history.tab == 4 => !self.query.trim().is_empty(),
            Page::Results if self.analysis.comparison.is_none() => {
                !self.query.trim().is_empty()
                    || (self.grid.pending_only && self.is_classification())
                    || (!self.analysis.all_frequencies
                        && self.project().is_some_and(|pr| {
                            self.analysis
                                .frequency_limit(pr, self.record_count())
                                .is_some()
                        }))
            }
            _ => false,
        }
    }

    pub(super) fn quick_export_options(
        meta: &Value,
        current: &str,
        filtered: bool,
        subsets: Subsets,
    ) -> Form {
        let counts = meta["result_counts"].clone();
        let keywords = meta["project_keyword_count"].as_u64().unwrap_or_default();
        let documents = meta["document_count"].as_u64().unwrap_or_default();
        let input = meta["input_sha256"].clone();
        let all = quick_tables(&counts, keywords, QuickScope::Full);
        let mut choices = vec![];
        if let Some(t) = all.iter().find(|t| t.key == current) {
            choices.push(("current".to_owned(), format!("仅当前表 · {}", t.label)));
            subsets.extend(&mut choices);
        }
        if !quick_tables(&counts, keywords, QuickScope::Summary).is_empty() {
            choices.push(("summary".into(), "汇总 · 不含逐篇记录".into()));
        }
        choices.push(("full".into(), "完整复核 · 含明细".into()));
        let mut fields = vec![Item::pick(
            "scope",
            "导出范围",
            choices[0].0.clone(),
            choices,
        )];
        for (key, label) in FORMATS {
            fields.push(Item::flag(key, label, key == "csv"));
        }
        let active = current.to_owned();
        let key = active.clone();
        let preview_rows = subsets.clone();
        Form::new("导出快速统计", fields)
            .with_role(forms::FormRole::QuickExport)
            .show_fields_when(|items, k| {
                !subsets::choosing(value(items, "scope")) || !subsets::non_tabular(k)
            })
            .choice_preview("非空表与行数", move |items| {
                preview_rows.preview(items).unwrap_or_else(|| {
                    quick_preview(items, &active, &counts, &all, keywords, documents, filtered)
                })
            })
            .commit("开始导出", move |s, v, w, cx| {
                let formats = enabled(&v)?;
                if v["scope"] == "current" {
                    check_current_chart(&formats, &key)?;
                }
                let pick = subsets.request(field(&v, "scope"))?;
                let scope = if pick.is_null() {
                    field(&v, "scope")
                } else {
                    "current"
                };
                s.send(
                    Op::ExportQuick,
                    json!({"input_sha256":input, "scope":scope,"row_selection":pick,
                        "current_table":key, "formats":formats}),
                    w,
                    cx,
                );
                Ok(())
            })
    }

    pub(super) fn export_options(
        run: &Value,
        files: &[Value],
        history: bool,
        current: &str,
        filtered: bool,
        subsets: Subsets,
    ) -> Form {
        let run_id = field(run, "run_id").to_owned();
        let inventory = Inventory::read(run);
        let incomplete = run["status"] == "partial";
        let rebuild = history || files.is_empty() || incomplete;
        let active = inventory.tables.iter().find(|t| t.key == current);
        let mut fields = vec![];
        if incomplete {
            let reasons = rows(&run["errors"])
                .iter()
                .filter_map(Value::as_str)
                .take(3)
                .collect::<Vec<_>>()
                .join("。");
            fields.push(Item::note(
                "仅部分完成",
                format!("{}。失效分支不会用过去的结果填补。", reasons),
            ));
        }
        if active.is_some() || !rebuild {
            let mut choices = vec![(
                "include".into(),
                if active.is_some() {
                    "包含当前表 · 自动补齐".into()
                } else {
                    "自动补齐所选格式".into()
                },
            )];
            if active.is_some() {
                choices.push(("current".into(), "仅当前表".into()));
                subsets.extend(&mut choices);
            }
            if !rebuild {
                choices.push(("original".into(), "严格复制原流程输出".into()));
            }
            fields.push(Item::pick("scope", "导出范围", "include", choices));
        }
        for (key, label) in FORMATS.into_iter().filter(|(k, _)| *k != "json") {
            let on = key == "xlsx"
                || (rebuild && key != "svg")
                || inventory.published_files(key) > 0
                || files
                    .iter()
                    .any(|f| f.as_str().is_some_and(|p| p.ends_with(&format!(".{key}"))));
            fields.push(Item::flag(key, label, on && (!incomplete || key != "html")));
            if incomplete && key == "html" {
                fields.push(
                    Item::flag(
                        "confirm_partial",
                        "我已核对失败分支，允许用本次可用结果生成报告",
                        false,
                    )
                    .hint("报告会注明部分完成及未生成结果的原因。"),
                );
            }
        }
        if !rebuild {
            fields.push(
                Item::flag("from_snapshot", "始终从已保存的数据表重新生成", false).hint(
                    "自动补齐只在缺表或缺格式时重建。勾选后每次都用默认格式重建，保留原文件。",
                ),
            );
        }
        fields.push(
            Item::flag(
                "include_audit",
                if active.is_some_and(|t| is_audit(&t.key)) {
                    "除当前表外，另加其余审计记录和逐篇词项"
                } else {
                    "重建时包含规则命中、元数据修改和逐篇词项"
                },
                false,
            )
            .hint("勾选会从运行记录重建。当前表若为明细表，已自动包含。"),
        );
        let current = current.to_owned();
        let preview_rows = subsets.clone();
        let preview = ProjectPreview {
            inventory,
            active: current.clone(),
            filtered,
            rebuild,
            run: format!(
                "{} · {}",
                field(run, "workflow_name"),
                timestamp(field(run, "started_at"))
            ),
        };
        Form::new(
            if history {
                "导出所选运行"
            } else {
                "导出本次运行"
            },
            fields,
        )
        .show_fields_when(|items, k| {
            if subsets::choosing(value(items,"scope")){return !subsets::non_tabular(k);}
            if k=="confirm_partial"{return value(items,"html")=="true";}
            !matches!(k, "from_snapshot" | "include_audit")
                || !matches!(value(items, "scope"), "current" | "original")
        })
        .with_role(if history {
            forms::FormRole::HistoryExport
        } else {
            forms::FormRole::RunExport
        })
        .choice_preview("将包含和排除的表", move |items| {
            preview_rows.preview(items).unwrap_or_else(||preview.render(items))
        })
        .commit("开始导出", move |s, v, w, cx| {
            let formats = enabled(&v)?;
            let confirm=if incomplete&&formats.contains(&"html"){
                anyhow::ensure!(v["confirm_partial"]==true,"请核对失败分支并勾选确认，再生成部分报告。");
                Some(run_id.clone())
            }else{None};
            let pick=subsets.request(field(&v,"scope"))?;
            let scope = if v["scope"] == "current" || !pick.is_null() {
                "current"
            } else if rebuild {
                "rebuild"
            } else {
                field(&v, "scope")
            };
            if scope != "original" {
                check_current_chart(&formats, &current)?;
            }
            let from_snapshot = rebuild
                || scope == "current"
                || (scope == "include"
                    && (v["from_snapshot"] == true || v["include_audit"] == true));
            s.send(
                Op::ExportProject,
                json!({
                    "formats":formats,"run_id":run_id,"confirm_partial_run":confirm,"row_selection":pick,"scope":scope,"current_table":current,
                    "from_snapshot":from_snapshot,"include_audit":v["include_audit"]==true
                }),
                w,
                cx,
            );
            Ok(())
        })
    }
}

pub(super) fn receipt(export: &Value, filtered: bool) -> Option<Item> {
    if export["chart_export"] == true {
        return Some(Item::note(
            "已保存当前图",
            "PNG 和 SVG 保存当前视图。JSON 还记录筛选条件、图表数据和来源，可能含图中省略的文档编号、标题或机构名。分享前请核对。",
        ));
    }
    if export["review_export"] == true {
        return Some(Item::note(
            "已导出人工复核",
            format!(
                "{} 行。文件可能包含原文片段和人工判断，分享前请核对。",
                export["rows"]
            ),
        ));
    }
    if let Some(s) = export.get("row_selection").filter(|s| s.is_object()) {
        let name = match field(s, "kind") {
            "marked" => "图中选集",
            "selected" => "选中行",
            _ => "当前显示顺序",
        };
        return Some(Item::note(
            "已导出选定记录",
            format!(
                "{name} · {} / {} 行。保留原表的分数、排名和比例。",
                s["rows"], s["total"]
            ),
        ));
    }
    let images_only = !rows(&export["files"]).is_empty()
        && rows(&export["files"])
            .iter()
            .all(|f| matches!(f["format"].as_str(), Some("png" | "svg")));
    let labels = |tables: &Value| {
        rows(tables)
            .iter()
            .map(|t| {
                if images_only {
                    field(t, "label").to_owned()
                } else {
                    format!("{} {} 行", field(t, "label"), t["rows"])
                }
            })
            .collect::<Vec<_>>()
            .join("、")
    };
    if !rows(&export["tables"]).is_empty() {
        if images_only {
            let images = rows(&export["files"]);
            let title = if images.iter().all(|f| f["format"] == "svg") {
                "已生成报告图 · 仅 SVG"
            } else if images.iter().all(|f| f["format"] == "png") {
                "已生成报告图 · 仅 PNG"
            } else {
                "已生成报告图 · PNG 和 SVG"
            };
            return Some(Item::note(title, labels(&export["tables"])));
        }
        let scope = match field(export, "quick_scope") {
            "summary" => "快速统计汇总",
            "current" => "快速统计当前表",
            "full" => "完整复核 · 含明细",
            _ if export["scope"] == "current" => "从运行记录重建当前表",
            _ => "从运行记录重建",
        };
        let mut summary = labels(&export["tables"]);
        if filtered
            && (export["quick_scope"] == "current" || export["scope"] == "current")
            && rows(&export["files"])
                .iter()
                .any(|file| data_format(field(file, "format")).is_some())
        {
            summary.push_str(" · 已导出整表，搜索和筛选只影响显示。");
        }
        return Some(Item::note(scope, summary));
    }
    let copied = export["published"].as_object()?;
    let active = field(export, "current_table");
    let mut output = copied
        .iter()
        .map(|(ext, tables)| {
            let description = if !tables.is_array() {
                "旧记录无法核对表清单".to_owned()
            } else if !active.is_empty() && !rows(tables).iter().any(|t| t["key"] == active) {
                format!("未包含当前表。{}", labels(tables))
            } else {
                labels(tables)
            };
            format!("{} · {description}", ext.to_uppercase())
        })
        .collect::<Vec<_>>();
    let files = rows(&export["files"]);
    if files.iter().any(|file| file["verified"] == false) {
        output.push("旧记录没有文件摘要，无法核验原件内容。".into());
    } else if !files.is_empty() && files.iter().all(|file| file["verified"] == true) {
        output.push("已核验所有副本的文件大小和 SHA-256 摘要。".into());
    }
    (!output.is_empty()).then(|| Item::note("已复制原流程输出", output.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::{Form, Studio, Table, checked, estimate, receipt, value};
    use serde_json::json;

    fn set(form: &mut Form, key: &str, text: &str) {
        let item = form.fields.iter_mut().find(|i| i.key == key).unwrap();
        item.value = text.into();
        form.refresh_preview();
    }

    #[test]
    fn filtered_quick_table_explains_complete_rows_before_and_after_export() {
        let meta = json!({"document_count":31,"project_keyword_count":5,
            "result_counts":{"keyword_result":1248,"frequency_table":73}});
        let mut form =
            Studio::quick_export_options(&meta, "keyword_result", true, Default::default());
        assert!(
            form.detail
                .contains("搜索和筛选只影响显示，CSV 导出当前表全部 1248 行。")
        );
        assert!(form.detail.contains("预计 1 个文件") && form.detail.contains("文档编号"));
        set(&mut form, "scope", "summary");
        assert!(!form.detail.contains("当前表全部"));
        assert!(
            form.fields
                .last()
                .unwrap()
                .value
                .contains("项目关键词 5 行")
        );
        set(&mut form, "scope", "current");
        set(&mut form, "csv", "false");
        set(&mut form, "html", "true");
        assert!(!form.detail.contains("当前表全部"));
        set(&mut form, "xlsx", "true");
        assert!(form.detail.contains("Excel 导出当前表全部 1248 行。"));

        let mut data = json!({"quick_scope":"current","tables":[
            {"key":"keyword_result","label":"关键词","rows":1248}],
            "files":[{"format":"csv"}]});
        assert_eq!(
            receipt(&data, true).unwrap().value,
            "关键词 1248 行 · 已导出整表，搜索和筛选只影响显示。"
        );
        assert_eq!(receipt(&data, false).unwrap().value, "关键词 1248 行");
        data["files"][0]["format"] = json!("html");
        assert!(!receipt(&data, true).unwrap().value.contains("整表"));
    }

    #[test]
    fn filtered_run_notice_uses_only_formats_known_to_include_the_active_table() {
        let run = json!({"run_id":"r","artifacts":[
            {"kind":"table","result_key":"frequency_table","row_count":322},
            {"kind":"table","result_key":"term_year_table","row_count":495},
            {"kind":"export","output_files":["counts.csv"],"output_keys":["frequency_table"]},
            {"kind":"export","output_files":["years.xlsx"],"output_keys":["term_year_table"]}]});
        let mut form = Studio::export_options(
            &run,
            &[json!("counts.csv")],
            false,
            "frequency_table",
            true,
            Default::default(),
        );
        assert!(form.detail.contains("Excel、CSV 导出当前表全部 322 行。"));
        set(&mut form, "scope", "original");
        assert!(form.detail.contains("XLSX 缺少当前表"));
        assert!(form.detail.contains("显示，CSV 导出当前表全部 322 行。"));
        set(&mut form, "csv", "false");
        assert!(!form.detail.contains("当前表全部"));
        set(&mut form, "scope", "current");
        assert!(form.detail.contains("Excel 导出当前表全部 322 行。"));
        set(&mut form, "xlsx", "false");
        assert!(!form.detail.contains("当前表全部"));
        assert!(form.detail.contains("请选择至少一种格式"));
    }

    #[test]
    fn quick_preview_updates_the_exact_counts_of_tables_before_export() {
        let meta = json!({"document_count":13,"project_keyword_count":7,"result_counts":{
            "frequency_table":98,"keyword_result":65,"audit_table":66,"filtered_documents":13}});
        let mut form =
            Studio::quick_export_options(&meta, "frequency_table", false, Default::default());
        assert_eq!(checked(&form.fields), ["csv"]);
        assert_eq!(value(&form.fields, "scope"), "current");
        assert!(!form.detail.contains("搜索和筛选"));
        assert!(form.detail.contains("预计 1 个文件"));
        set(&mut form, "scope", "summary");
        assert!(form.detail.contains("2 张表") && form.detail.contains("预计 2 个文件"));
        let preview = &form.fields.last().unwrap().value;
        assert!(preview.contains("项目关键词 7 行") && !preview.contains("关键词 65 行"));
        assert!(
            preview.contains("排除 · 规则命中 66 行") && preview.contains("排除逐篇关键词 58 行")
        );
        set(&mut form, "scope", "full");
        for format in ["xlsx", "png", "html", "json"] {
            set(&mut form, format, "true");
        }
        assert!(form.detail.contains("逐篇分词") && form.detail.contains("预计至多 10 个文件"));
        assert!(form.detail.contains("机构别名") && form.detail.contains("原文样本"));
        let details = &form.fields.last().unwrap().value;
        assert!(details.contains("内嵌图按所选整表") && details.contains("预览外的文档编号"));
        assert!(form.fields.last().unwrap().value.contains("关键词 65 行"));
        set(&mut form, "scope", "current");
        set(&mut form, "png", "false");
        assert!(form.detail.contains("预计 4 个文件"));
    }

    #[test]
    fn original_receipts_only_claim_verification_for_checked_bytes() {
        let mut copy =
            json!({"published":{"csv":null},"files":[{"format":"csv","verified":false}]});
        let note = receipt(&copy, false).unwrap().value;
        assert!(note.contains("无法核验原件内容") && note.contains("无法核对表清单"));
        copy["files"][0]["verified"] = true.into();
        assert!(
            receipt(&copy, false)
                .unwrap()
                .value
                .contains("已核验所有副本")
        );
        copy["files"][0] = json!({"format":"csv"});
        assert!(!receipt(&copy, false).unwrap().value.contains("已核验"));
    }

    #[test]
    fn current_project_preview_distinguishes_an_extra_csv_from_the_original_workbook() {
        let run = json!({"run_id":"r","artifacts":[
            {"kind":"table","result_key":"frequency_table","row_count":8},
            {"kind":"table","result_key":"semantic_stance","row_count":12},
            {"kind":"table","result_key":"filtered_documents","row_count":12},
            {"kind":"export","output_files":["words.csv","stance.csv"],"output_keys":["frequency_table","semantic_stance"]},
            {"kind":"export","output_files":["tables.xlsx"],"output_keys":["frequency_table"]}]});
        let mut form = Studio::export_options(
            &run,
            &[json!("words.csv")],
            false,
            "semantic_stance",
            false,
            Default::default(),
        );
        assert!(form.detail.contains("自动重建") && form.detail.contains("立场识别 12 行"));
        assert!(form.fields.last().unwrap().value.contains("人工改判"));
        assert!(
            form.fields
                .last()
                .unwrap()
                .value
                .contains("排除 · 过滤后词项 12 行")
        );
        set(&mut form, "scope", "original");
        assert!(form.detail.contains("XLSX 缺少当前表"));
        set(&mut form, "scope", "include");
        set(&mut form, "xlsx", "false");
        assert!(form.detail.contains("复制 2 个文件"));
        assert!(
            form.fields
                .last()
                .unwrap()
                .value
                .contains("无法核验原件内容")
        );
        set(&mut form, "scope", "current");
        assert!(
            !form
                .fields
                .last()
                .unwrap()
                .value
                .contains("无法核验原件内容")
        );
        assert!(form.detail.contains("预计 1 个文件") && form.detail.contains("仅当前表"));
        assert!(
            form.fields
                .last()
                .unwrap()
                .value
                .contains("包含 · 立场识别 12 行")
        );
        let copied = json!({"current_table":"semantic_stance","published":{"xlsx":[{"key":"frequency_table","label":"词频","rows":8}]}});
        assert!(
            receipt(&copied, false)
                .unwrap()
                .value
                .contains("未包含当前表")
        );
        set(&mut form, "html", "true");
        let details = &form.fields.last().unwrap().value;
        assert!(details.contains("整次运行的方法说明") && details.contains("逐篇标签"));
        set(&mut form, "scope", "original");
        let details = &form.fields.last().unwrap().value;
        assert!(details.contains("原 HTML") && !details.contains("逐篇标签"));
        let chart = receipt(&json!({"chart_export":true}), false).unwrap();
        assert!(chart.value.contains("图中省略的文档编号"));
    }

    #[test]
    fn images_only_cannot_silently_switch_to_another_table() {
        let run = json!({"run_id":"r","artifacts":[
            {"kind":"table","result_key":"frequency_table","row_count":7},
            {"kind":"table","result_key":"term_document_table","row_count":80},
            {"kind":"export","output_files":["frequency.png"],"output_keys":["frequency_table"]}]});
        let mut form = Studio::export_options(
            &run,
            &[json!("frequency.png")],
            false,
            "term_document_table",
            false,
            Default::default(),
        );
        set(&mut form, "xlsx", "false");
        assert!(form.detail.contains("当前表没有对应的 PNG"));
        set(&mut form, "scope", "original");
        assert!(form.detail.contains("PNG 缺少当前表"));
        let meta = json!({"document_count":24,"result_counts":{"frequency_table":7,"term_document_table":80}});
        let mut quick =
            Studio::quick_export_options(&meta, "term_document_table", false, Default::default());
        set(&mut quick, "png", "true");
        set(&mut quick, "csv", "false");
        assert!(quick.detail.contains("当前表没有对应的 PNG"));
        set(&mut quick, "scope", "full");
        let preview = &quick.fields.last().unwrap().value;
        assert!(preview.contains("可出报告图 · 词频 7 行") && preview.contains("排除 · "));
        assert!(!preview.contains("包含 · "));
        let data = json!({"tables":[{"key":"frequency_table","label":"词频","rows":7}],
            "files":[{"format":"png","chart_table":"frequency_table"}]});
        assert_eq!(receipt(&data, true).unwrap().value, "词频");
        let mut vectors = data.clone();
        vectors["files"][0]["format"] = "svg".into();
        assert_eq!(
            receipt(&vectors, true).unwrap().label,
            "已生成报告图 · 仅 SVG"
        );
        vectors["files"]
            .as_array_mut()
            .unwrap()
            .push(data["files"][0].clone());
        assert!(
            receipt(&vectors, true)
                .unwrap()
                .label
                .ends_with("PNG 和 SVG")
        );
        assert_eq!(
            estimate(
                &[&Table {
                    key: "frequency_table".into(),
                    label: "词频".into(),
                    rows: 7
                }],
                &["svg", "png"]
            ),
            "预计至多 2 个文件"
        );
    }
}
