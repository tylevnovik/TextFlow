//! A chart snapshot is an explicit export of the current view. It cannot
//! replace report files, run history or the active result table.
use super::{Task, store};
use crate::{
    model::{Progress, field, rows},
    repository::{self, ProjectSource},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fs::File, path::Path};
use textflow_compute::{Report, RunControl};
use textflow_files::figure::{Plot, View};

pub(super) fn run(
    root: &Path,
    manifest: &Value,
    p: &Value,
    data: &Value,
    task: &mut Task<'_>,
) -> Result<Value> {
    let run = rows(&manifest["run_history"])
        .last()
        .context("请先运行工作流")?;
    let id = field(run, "run_id");
    ensure!(
        !id.is_empty()
            && id == field(p, "run_id")
            && matches!(field(run, "status"), "completed" | "partial"),
        "最近一次运行已经变化，请刷新图表后再保存"
    );
    let view = View::deserialize(data)?;
    let a = rows(&run["artifacts"])
        .iter()
        .find(|a| a["run_id"] == id && a["kind"] == "table" && a["result_key"] == view.key)
        .context("当前运行没有对应结果表，请重新选择")?;
    ensure!(
        a["row_count"] == view.total,
        "图表与已保存结果行数不一致，请刷新后重试"
    );
    // The display order may change. Each point must still belong to the
    // original archived table. A substituted row with the right count is stale.
    if let Plot::Mapped { indices, rows } = &view.plot {
        let source = super::evidence::data(&store::connect(root, false)?, run, &view.key)?;
        let same = indices.len() == rows.len()
            && indices
                .iter()
                .zip(rows)
                .all(|(&i, r)| source.get(i) == Some(r));
        ensure!(same, "图表数据与原运行中的记录不一致，请刷新图表后再保存");
    }
    let plan = &run["execution_plan"];
    let source = json!({"run_id":id,"artifact_id":a["artifact_id"],"node_id":a["node_id"],
        "workflow_hash":run["workflow_hash"],"input_sha256":plan["input_sha256"],
        "output":plan["analysis_outputs"][&view.key],"count_input":plan["count_inputs"][&view.key],
        "algorithm":plan["algorithms"][field(a,"node_id")]});
    save(root, manifest, view, source, task)
}

pub(crate) fn quick(
    src: &ProjectSource,
    report: &Report,
    data: &Value,
    control: &RunControl,
    emit: &mut dyn FnMut(Progress),
) -> Result<Value> {
    // QuickResult::export has already validated the input digest and project.
    let control = &control.clone().guard_memory();
    let mut task = Task::start(control, emit);
    task.step(0.02, "核对快速统计")?;
    let manifest = repository::file(&src.root().join("project.json"))?;
    ensure!(src.matches(field(&manifest, "id")), "当前项目已切换");
    let view = View::deserialize(data)?;
    ensure!(
        report.tables.view(&view.key, 0)?.0 == view.total,
        "统计已变化，请重新选择图表"
    );
    let source = json!({"quick":true,"input_sha256":report.input_sha256,
        "document_count":report.document_count,"options":quick_options(report, &view.key)});
    save(src.root(), &manifest, view, source, &mut task)
}

// Unlike the full review report, this sidecar travels with one chart. Only
// include typed settings for that view. Options also holds private free text
// such as institution alias maps, spelling exceptions and model prompts.
fn quick_options(report: &Report, key: &str) -> Value {
    let o = &report.options;
    let t = &o.tuning;
    let mut options = json!({
        "language_mode":o.language_mode,"tokenizer_backend":o.tokenizer_backend,
        "phrase_matching":o.phrase_matching,"english_lemma":o.english_lemma,
        "protect_negations":o.protect_negations,"normalize_time_expr":o.normalize_time_expr,
        "min_token_length":o.min_token_length,"max_token_length":o.max_token_length,
        "min_term_frequency":o.min_term_frequency,"min_document_frequency":o.min_document_frequency,
        "filter_numeric_tokens":o.filter_numeric_tokens
    });
    let key = crate::result_base(key);
    if matches!(key, "keyword_result" | "institution_keyword_cooccurrence") {
        options["keyword_method"] = json!(o.keyword_method);
        options["top_k_per_doc"] = o.top_k_per_doc.into();
        if let Some(run) = report.operations.get("keyword_extraction") {
            options["effective_keyword_method"] = run.method.into();
        }
    }
    options["tuning"] = match key {
        "cooccurrence_table" => {
            options["cooccurrence_window"] = o.cooccurrence_window.into();
            options["min_cooccurrence"] = o.min_cooccurrence.into();
            json!({"cooccurrence_unit":t.cooccurrence_unit,"cross_sentence":t.cross_sentence,
                "cooccurrence_score":t.cooccurrence_score,"pair_limit":t.pair_limit,
                "pair_min_docs":t.pair_min_docs})
        }
        "term_document_table" => json!({"document_min_count":t.document_min_count,
            "document_term_limit":t.document_term_limit}),
        "term_year_table" => json!({"annual_min_tf":t.annual_min_tf,
            "annual_min_df":t.annual_min_df,"annual_term_limit":t.annual_term_limit}),
        "frequency_table" => json!({"frequency_sort":t.frequency_sort,
            "frequency_min_tf":t.frequency_min_tf,"frequency_min_df":t.frequency_min_df}),
        "similarity_table" => {
            options["similarity_method"] = json!(o.similarity_method);
            options["min_similarity"] = o.min_similarity.into();
            options["similarity_top_k"] = o.similarity_top_k.into();
            json!({})
        }
        "selected_feature_terms" => {
            options["feature_term_count"] = json!(o.feature_term_count);
            json!({"feature_ranking":t.feature_ranking})
        }
        "topic_summary_table" => {
            options["topic_model"] = json!(o.topic_model);
            let mut typed = json!({"topic_seed":t.topic_seed,"topic_quality_terms":t.topic_quality_terms,"topic_stability_runs":t.topic_stability_runs});
            if options["topic_model"]["topic_algorithm"] == "lda" {
                typed["lda_iterations"] = t.lda_iterations.into();
            } else {
                typed["nmf_iterations"] = t.nmf_iterations.into();
            }
            typed
        }
        "clustering_result" | "document_group_summary" => {
            options["cluster_k"] = o.cluster_k.into();
            json!({"document_weight":t.document_weight,"document_iterations":t.document_iterations})
        }
        "keyword_cluster_result" => {
            options["cluster_k"] = o.cluster_k.into();
            json!({"keyword_weight":t.keyword_weight,"keyword_iterations":t.keyword_iterations})
        }
        "institution_keyword_cooccurrence" => json!({
            "institution_keyword_counting":t.institution_keyword_counting,
            "institution_keyword_by_year":t.institution_keyword_by_year,
            "institution_keyword_min_count":t.institution_keyword_min_count
        }),
        "institution_topic_cooccurrence" | "institution_group_summary" => {
            let mut typed = json!({
                "institution_topic_counting":t.institution_topic_counting,
                "institution_topic_by_year":t.institution_topic_by_year,
                "institution_topic_min_count":t.institution_topic_min_count,
            });
            if let Some(k) = o.institution_topic_k {
                typed["basis"] = "refit".into();
                typed["institution_topic_k"] = k.into();
                typed["institution_topic_seed"] = t.institution_topic_seed.into();
                typed["institution_topic_algorithm"] = json!(t.institution_topic_algorithm);
                if typed["institution_topic_algorithm"] == "lda" {
                    typed["institution_lda_iterations"] = t.institution_lda_iterations.into();
                } else {
                    typed["institution_nmf_iterations"] = t.institution_nmf_iterations.into();
                }
            } else if o.institution_keyword_members {
                typed["basis"] = "keyword_members".into();
                typed["keyword_cluster_k"] = o
                    .branches
                    .as_ref()
                    .map_or(o.cluster_k, |b| b.keyword_cluster_k)
                    .into();
                typed["keyword_weight"] = json!(t.keyword_weight);
                typed["keyword_iterations"] = t.keyword_iterations.into();
            } else {
                typed["basis"] = "document_members".into();
                typed["document_cluster_k"] = o.cluster_k.into();
                typed["document_weight"] = json!(t.document_weight);
                typed["document_iterations"] = t.document_iterations.into();
            }
            typed
        }
        "keyword_result" => {
            options["top_k_project"] = o.top_k_project.into();
            json!({"keyword_min_chars":t.keyword_min_chars,"project_min_docs":t.project_min_docs,
                "project_scoring":t.project_scoring,"yake_include_title":t.yake_include_title,
                "yake_include_keywords":t.yake_include_keywords,"yake_max_words":t.yake_max_words,
                "rank_window":t.rank_window,"rank_damping":t.rank_damping,
                "rank_iterations":t.rank_iterations,"term_support":t.term_support,
                "nc_context_weight":t.nc_context_weight})
        }
        _ => json!({}),
    };
    options
}

fn save(
    root: &Path,
    manifest: &Value,
    view: View,
    source: Value,
    task: &mut Task<'_>,
) -> Result<Value> {
    task.step(0.1, "核对图表范围与可用内存")?;
    ensure!(
        task.control
            .memory_budget()?
            .usable_bytes
            .is_none_or(|bytes| bytes >= view.png_workspace(320)),
        "当前可用内存不足以保存 PNG，请稍后重试"
    );
    let target = store::directory(root, "exports")?.join(store::id("当前图"));
    let project = field(manifest, "name");
    let origin = if source["quick"] == true {
        "快速统计 · 未写入运行历史"
    } else {
        field(&source, "run_id")
    };
    let mut caption = format!("{origin} · {}", view.key);
    let input = &source["count_input"];
    if crate::result_base(&view.key) == "cooccurrence_table" {
        let options = &source["options"];
        let window = input["window"]
            .as_u64()
            .or_else(|| options["cooccurrence_window"].as_u64());
        let unit = [input, options, &options["tuning"]]
            .into_iter()
            .find_map(|o| o["cooccurrence_unit"].as_str())
            .unwrap_or_default();
        if let Some(size) = window
            && matches!(unit, "" | "window")
        {
            caption.push_str(&format!(" · 窗口 {size} 词"));
        }
    }
    textflow_files::publish(&target, |stage| {
        task.step(0.25, "绘制当前图 · PNG 与 SVG")?;
        view.save(stage, project, &caption)?;
        task.step(0.90, "保存筛选、图例与数据点")?;
        serde_json::to_writer_pretty(
            File::create_new(stage.join("当前图.json"))?,
            &json!({
                "version":1,"project_id":manifest["id"],"project":project,"source":source,"view":view,
                "note":"当前视图的图形数据。index 和 selected 是原始结果表从 0 开始的行号，聚合图只记录代表行。sort 的第二项为 true 时按降序排列。"
            }),
        )?;
        task.commit("核对输出文件", "保存当前图")
    })?;
    let files = ["png", "svg", "json"]
        .map(|ext| json!({"path":target.join(format!("当前图.{ext}")),"format":ext}));
    Ok(
        json!({"chart_export":true,"export_dir":target,"run_id":source["run_id"],"files":files,
        "missing_formats":[],"result_key":view.key,"title":view.title}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chart_metadata_names_only_its_own_summary_controls() -> Result<()> {
        let mut report = textflow_compute::analyze(serde_json::from_value(json!({
            "stage":"filtered",
            "documents":[{"doc_id":"a","filtered_tokens":["a","b"]},{"doc_id":"b","filtered_tokens":["c","d"]}],
            "options":{"topic_model":{"topic_algorithm":"lda","topic_model_k":1},"cluster_k":2,"document_clusters":true,
                "institution_topics":true,"tuning":{"institution_topic_aliases":"private=hidden","topic_seed":17}}
        }))?)?;
        let doc = quick_options(&report, "document_group_summary");
        let model = quick_options(&report, "topic_summary_table");
        let group = quick_options(&report, "institution_group_summary");
        assert_eq!(doc["cluster_k"], 2);
        assert!(doc.get("topic_model").is_none());
        assert_eq!(model["topic_model"]["topic_model_k"], 1);
        assert_eq!(model["tuning"]["topic_seed"], 17);
        assert_eq!(model["tuning"]["lda_iterations"], 20);
        assert!(
            model.get("cluster_k").is_none() && model["tuning"].get("nmf_iterations").is_none()
        );
        assert_eq!(group["tuning"]["basis"], "document_members");
        assert!(
            !group.to_string().contains("private")
                && group["tuning"].get("institution_topic_seed").is_none()
        );
        report.options.institution_topic_k = Some(3);
        let fit = quick_options(&report, "institution_group_summary");
        assert_eq!(fit["tuning"]["institution_topic_seed"], 42);
        assert_eq!(fit["tuning"]["institution_nmf_iterations"], 240);
        assert!(fit["tuning"].get("institution_lda_iterations").is_none());
        Ok(())
    }
    #[test]
    fn current_view_validates_its_run_and_table_before_publishing() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let manifest = json!({"id":"p","name":"项目甲","run_history":[{"run_id":"run-1","status":"completed",
            "execution_plan":{"count_inputs":{"cooccurrence_table__2":{"window":11}}},
            "artifacts":[{"artifact_id":"artifact-1","node_id":"cooc2","run_id":"run-1","kind":"table","result_key":"cooccurrence_table__2","row_count":300}]}]});
        let mut data = json!({"key":"cooccurrence_table__2","title":"共现网络","query":"数据","sort":["score",true],"sort_label":"按得分降序",
            "visible":2,"loaded":50,"total":300,"selected":5,"selection":"中心 · 数据",
            "plot":{"kind":"network","center":"数据","identity":"数据","order":"降序","metric":"PMI",
                "limit":1,"total":2,"links":[{"name":"研究","identity":"研究","quantity":"1.2000","value":1.2,"index":17,"strength":1.0,"tooltip":"数据 × 研究"}]}});
        let control = RunControl::watched();
        let mut emit = |_: Progress| {};
        let mut task = Task::start(&control, &mut emit);
        assert!(
            run(
                tmp.path(),
                &manifest,
                &json!({"run_id":"old"}),
                &data,
                &mut task
            )
            .is_err()
        );
        let request = json!({"run_id":"run-1"});
        data["total"] = 301.into();
        assert!(run(tmp.path(), &manifest, &request, &data, &mut task).is_err());
        assert!(!tmp.path().join("exports").exists());
        data["total"] = 300.into();
        let reply = run(tmp.path(), &manifest, &request, &data, &mut task)?;
        assert_eq!(reply["chart_export"], true);
        assert_eq!(rows(&reply["files"]).len(), 3);
        let saved = repository::file(Path::new(field(&reply["files"][2], "path")))?;
        assert_eq!(saved["source"]["count_input"]["window"], 11);
        assert!(std::fs::read_to_string(field(&reply["files"][1], "path"))?.contains("窗口 11 词"));
        assert_eq!(saved["source"]["node_id"], "cooc2");
        assert_eq!(saved["view"]["plot"]["links"][0]["index"], 17);
        assert_eq!(saved["view"]["sort"], json!(["score", true]));
        assert_eq!(saved["view"]["query"], "数据");
        assert_eq!(saved["view"]["pending_only"], false);
        assert_eq!(saved["view"]["loaded"], 50);
        assert!(!tmp.path().join("runs").exists());
        Ok(())
    }

    #[test]
    fn pending_classifications_keep_the_filter_in_both_chart_artifacts() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let manifest = json!({"id":"p","name":"项目甲","run_history":[{"run_id":"r","status":"completed",
            "artifacts":[{"run_id":"r","kind":"table","result_key":"semantic_stance__2","row_count":12}]}]});
        let view = json!({"key":"semantic_stance__2","title":"立场分布","query":"停车","sort":null,
            "pending_only":true,"sort_label":"原顺序","visible":3,"loaded":12,"total":12,"selected":4,
            "selection":"待确认","plot":{"kind":"bars","vertical":false,"metric":"篇",
                "bars":[{"name":"待确认","value":3,"quantity":"3","index":4}]}});
        let control = RunControl::watched();
        let mut emit = |_: Progress| {};
        let mut task = Task::start(&control, &mut emit);
        let reply = run(
            tmp.path(),
            &manifest,
            &json!({"run_id":"r"}),
            &view,
            &mut task,
        )?;
        let saved = repository::file(Path::new(field(&reply["files"][2], "path")))?;
        let svg = std::fs::read_to_string(field(&reply["files"][1], "path"))?;
        assert_eq!(saved["view"]["pending_only"], true);
        assert_eq!(saved["view"]["visible"], 3);
        assert!(svg.contains("只看待确认") && svg.contains("停车") && svg.contains("3 / 12 行"));
        assert!(std::fs::read(field(&reply["files"][0], "path"))?.starts_with(b"\x89PNG"));
        Ok(())
    }
}
