//! Start the shipping GPUI application against a brand-new temporary workspace,
//! exercise the Rust-only path and stop. No test hooks are active in normal use.
use super::*;
use std::{env, fs, io::Write, time::Duration};

pub fn requested() -> bool {
    if env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new("--self-check")) {
        return false;
    }
    let valid = env::var_os("TEXTFLOW_WORKSPACE_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && !p.exists() && p.file_name().is_some())
        .and_then(|p| p.parent()?.canonicalize().ok())
        .zip(env::temp_dir().canonicalize().ok())
        .is_some_and(|(parent, root)| parent.starts_with(root));
    if !valid {
        eprintln!("Use a new TEXTFLOW_WORKSPACE_ROOT below the temporary directory.");
        std::process::exit(2);
    }
    true
}

pub fn exercise(view: Entity<Studio>, w: &mut Window, cx: &mut App) {
    w.spawn(cx, async move |cx| {
        let mut started = false;
        let mut report = json!({"error":"startup timed out"});
        for _ in 0..1200 {
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
            let state = view.update_in(cx, |s, w, cx| {
                if let Some(error) = s.error.as_ref() {
                    return Some(json!({"error":error}));
                }
                if !s.ready || s.busy.is_some() {
                    return None;
                }
                if !started {
                    let ids =
                        s.ws.corpus
                            .iter()
                            .take(18)
                            .map(|d| field(d, "doc_id"))
                            .collect::<Vec<_>>();
                    if ids.is_empty() {
                        return Some(json!({"error":"missing teaching projects"}));
                    }
                    s.send(
                        Op::QuickAnalyze,
                        json!({"doc_ids":ids,"include_dictionary":true,"options":{
                            "similarity":true,"feature_terms":true,"keywords":true,"institution_keywords":true,
                            "include_tokens":true,"min_similarity":0.0,"document_clusters":true,
                            "keyword_clusters":true,"institution_topics":true}}),
                        w,
                        cx,
                    );
                    started = true;
                    return None;
                }
                let summary = s.analysis.quick.as_ref()?;
                Some(json!({
                    "version":env!("CARGO_PKG_VERSION"),
                    "projects":s.ws.recent_projects.len(),"nodes":s.ws.node_definitions.len(),
                    "profiles":s.ws.profiles.len(),"documents":s.ws.corpus.len(),
                    "stat_documents":summary["document_count"],"token_count":summary["token_count"],
                    "stat_tables":summary["result_counts"],"compute_ms":summary["duration_ms"],
                    "engine":summary["engine"]
                }))
            });
            match state {
                Ok(Some(r)) => {
                    report = r;
                    break;
                }
                Err(e) => {
                    report = json!({"error":format!("{e:#}")});
                    break;
                }
                Ok(None) => (),
            }
        }
        if let Ok(root) = engine::default_workspace()
            && let Ok(mut file) = fs::File::create_new(root.join("self-check.json"))
        {
            let _ = writeln!(file, "{report}");
        }
        let _ = cx.update(|_, cx| cx.quit());
    })
    .detach();
}
