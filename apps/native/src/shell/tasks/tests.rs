use super::{
    Command, Completion, Event, Op, Outcome, Progress, Reply, RunRequest, Value, Workflow, json,
};

fn reply(value: Value) -> Reply {
    Reply {
        value,
        panel: None,
        workspace: None,
        concordance: None,
        packed: None,
    }
}

fn progress() -> Event {
    Event::Progress(Progress {
        progress: 0.4,
        message: "checking".into(),
        detail: None,
    })
}

// All events are already in the queue. Poll once so a broken terminal path
// fails immediately instead of waiting for a real window or a worker thread.
fn receive(events: Vec<Event>, progress: impl FnMut(Progress) -> bool) -> Option<Completion> {
    use std::task::{Context, Poll, Waker};
    let (tx, rx) = async_channel::unbounded();
    for event in events {
        tx.try_send(event).unwrap();
    }
    drop(tx);
    let mut future = std::pin::pin!(Completion::receive(rx, progress));
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(end) => end,
        Poll::Pending => panic!("finished queue did not settle"),
    }
}

#[test]
fn admission_preserves_dirty_work_and_never_replaces_an_active_request() {
    for op in [Op::OpenProject, Op::LoadWorkspace, Op::RunExperimentMatrix] {
        assert!(Command::prepare(op, json!({}), None, true, false, "p").is_err());
    }
    for op in [Op::SaveProject, Op::RunWorkflow, Op::LoadResult] {
        assert!(Command::prepare(op, json!({}), Some(Op::SaveProject), false, false, "p").is_err());
    }
    let patch = json!({"id":"p", "active_workflow_id":"flow"});
    let save = Command::prepare(Op::SaveProject, patch.clone(), None, true, false, "p").unwrap();
    assert_eq!(save.data, patch);
}

#[test]
fn foreground_requests_preserve_explicit_scope_and_use_packed_tables() {
    for op in [Op::LoadWorkspace, Op::ListModels, Op::VerifyModel] {
        let request = Command::prepare(op, json!({}), None, false, false, "current").unwrap();
        assert_eq!(request.data, json!({}));
    }
    for op in [Op::LoadResult, Op::LoadQuickTable, Op::LoadArtifactPayload] {
        let request = Command::prepare(op, json!({"key":"k"}), None, false, false, "p").unwrap();
        assert_eq!(
            request.data,
            json!({"key":"k","project_id":"p","columnar":true})
        );
    }
    let scope = json!({"project_id":"other", "run_mode":"incremental"});
    let request =
        Command::prepare(Op::RunWorkflow, scope.clone(), None, false, false, "p").unwrap();
    assert_eq!(request.data, scope);
}

#[test]
fn first_terminal_event_wins_and_a_lost_view_ends_the_pump() {
    let mut seen = 0;
    let end = receive(
        vec![
            progress(),
            Event::Complete(Ok(reply(json!({})))),
            progress(),
            Event::Complete(Err(anyhow::anyhow!("late").into())),
        ],
        |p| {
            assert_eq!(p.message, "checking");
            seen += 1;
            true
        },
    )
    .unwrap();
    assert_eq!(seen, 1);
    assert_eq!(end.outcome(Op::SaveProject), Outcome::Succeeded);
    assert!(
        receive(
            vec![progress(), Event::Complete(Ok(reply(json!({}))))],
            |_| false
        )
        .is_none()
    );
}

#[test]
fn loss_of_connection_consumes_pending_state_without_resubmitting_a_write() {
    let end = receive(vec![progress()], |_| true).unwrap();
    assert_eq!(end.outcome(Op::SaveProject), Outcome::Disconnected);
    for outcome in [
        Outcome::Disconnected,
        Outcome::FailedAfterCommit,
        Outcome::Stopped,
    ] {
        let mut pending = Some("editor");
        assert!(outcome.take_editor(&mut pending).is_none());
        assert!(pending.is_none());
        let mut waiting = Some(RunRequest::workflow("p", &Workflow::default(), true));
        assert!(outcome.take_run(Op::SaveProject, &mut waiting).is_none());
        assert!(waiting.is_none());
    }
}

#[test]
fn confirmed_precommit_failure_restores_one_editor_regardless_of_its_message() {
    let err = anyhow::anyhow!("操作已提交？这是表单校验提示");
    let end = receive(vec![Event::Complete(Err(err.into()))], |_| true).unwrap();
    let outcome = end.outcome(Op::SaveProject);
    assert_eq!(outcome, Outcome::Failed);
    let mut pending = Some("draft");
    assert_eq!(outcome.take_editor(&mut pending), Some("draft"));
    assert!(outcome.take_editor(&mut pending).is_none());
    let mut waiting = Some(RunRequest::workflow("p", &Workflow::default(), true));
    assert!(outcome.take_run(Op::SaveProject, &mut waiting).is_none());
    assert!(waiting.is_none());
}

#[test]
fn only_a_matching_save_resumes_the_approved_run_once() {
    let mut flow = Workflow {
        workflow_id: "flow".into(),
        ..Default::default()
    };
    let mut waiting = Some(RunRequest::workflow("p", &flow, true));
    let request = Outcome::Succeeded
        .take_run(Op::SaveProject, &mut waiting)
        .unwrap();
    assert!(request.matches_saved("p", &flow));
    assert!(!request.matches_saved("other", &flow));
    flow.workflow_id = "other".into();
    assert!(!request.matches_saved("p", &flow));
    assert_eq!(request.payload["run_mode"], "incremental");
    assert!(
        Outcome::Succeeded
            .take_run(Op::SaveProject, &mut waiting)
            .is_none()
    );

    waiting = Some(request);
    assert!(
        Outcome::Succeeded
            .take_run(Op::OpenProject, &mut waiting)
            .is_none()
    );
    assert!(waiting.is_none());
}

#[test]
fn a_stopped_import_keeps_its_mapping_and_a_stopped_matrix_keeps_its_snapshot() {
    let mut stopped = reply(json!({"stopped":true}));
    stopped.workspace = Some(Box::default());
    let end = receive(vec![Event::Complete(Ok(stopped))], |_| true).unwrap();
    assert_eq!(end.outcome(Op::RunExperimentMatrix), Outcome::Stopped);
    assert_eq!(end.outcome(Op::LoadTable), Outcome::Succeeded);
    let imported = end.outcome(Op::ImportProjectFiles);
    assert_eq!(imported, Outcome::Stopped);
    assert!(!imported.invalidates_preview(Op::ImportProjectFiles));
    for outcome in [
        Outcome::Failed,
        Outcome::FailedAfterCommit,
        Outcome::Disconnected,
    ] {
        assert!(outcome.invalidates_preview(Op::ImportProjectFiles));
        assert!(!outcome.invalidates_preview(Op::SaveProject));
    }
    assert!(matches!(
        end,
        Completion::Reply(Reply {
            workspace: Some(_),
            ..
        })
    ));
}

#[test]
fn recovery_needs_an_explicit_refresh_and_keeps_drafts_with_their_original_project() {
    for op in [
        Op::SaveProject,
        Op::RunWorkflow,
        Op::ImportProjectFiles,
        Op::OpenProject,
    ] {
        assert!(Command::prepare(op, json!({}), None, true, true, "old").is_err());
    }
    assert!(Command::prepare(Op::LoadWorkspace, json!({}), None, true, true, "old").is_ok());
    assert!(super::Worker::ReloadRequired.needs_reload());

    let refresh = |id: &str| {
        let mut data = reply(Value::Null);
        let project = serde_json::from_value(json!({
            "id":id,"name":"example","description":"","updated_at":"","source_files":[],
            "settings":{},"workflow_definitions":[],"active_workflow_id":"flow","import_template":{},
            "dictionary_set":{"collections":{}},"run_history":[],"results":{},"result_counts":{},
            "corpus_resources":[],"corpus_views":[],"ingestion_specs":[],"review_tasks":[],
            "experiment_specs":[],"artifact_records":[]
        })).unwrap();
        data.workspace = Some(Box::new(textflow_core::model::Workspace {
            current_project: Some(project),
            ..Default::default()
        }));
        Completion::Reply(data)
    };
    let outcome = |id, dirty| {
        refresh(id)
            .check_refresh(Op::LoadWorkspace, dirty, "old")
            .outcome(Op::LoadWorkspace)
    };
    assert_eq!(outcome("other", true), Outcome::Failed);
    assert_eq!(outcome("other", false), Outcome::Succeeded);
    assert_eq!(outcome("old", true), Outcome::Succeeded);
}
