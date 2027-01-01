use anyhow::Result;
use serde_json::{Value, json};
use textflow_core::engine::{Action::*, Config, Session};

#[test]
#[ignore = "requires verified lvdou-tts, kokoro-zh and kokoro-v1 plus TEXTFLOW_INFER_BIN"]
fn speech_archive_roundtrip() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut session = Session::new(Config::for_workspace(temp.path().join("workspace"))?);
    session.execute(LoadWorkspace, &json!({}), |_| {})?;
    let ws = session
        .execute(
            CreateProject,
            &json!({"name":"语音测试","empty":true}),
            |_| {},
        )?
        .workspace
        .unwrap();
    let project = ws.current_project.as_ref().unwrap();
    let mut graph = ws.workflow().unwrap().clone();
    let mut node = |kind: &str, config: Value| {
        let id = graph.add(ws.definition(kind).unwrap(), Default::default());
        for (k, v) in config.as_object().unwrap() {
            graph.node_mut(&id).unwrap().config[k] = v.clone();
        }
        id
    };
    let a = node(
        "table_input",
        json!({"table_text":"id,text\n1,银行门口的行人。\n2,\n3,今天读了十二篇文章。"}),
    );
    let x = node("save_wav", json!({}));
    let y = node("save_wav", json!({"speech_speed":1.5}));
    for sink in [&x, &y] {
        graph.connect(&a, "source_rows", sink, "table_in", &ws.port_compatibility)?;
    }
    let execute = |session: &mut Session,
                   project: &textflow_core::model::Project,
                   graph: &textflow_core::workflow::Workflow|
     -> Result<()> {
        session.execute(SaveProject, &project.workflow_patch(graph), |_| {})?;
        session.execute(
            RunWorkflow,
            &json!({"project_id":project.id,"execution_mode":"rust","run_mode":"incremental"}),
            |_| {},
        )?;
        Ok(())
    };
    execute(&mut session, project, &graph)?;
    let reopened = session
        .execute(OpenProject, &json!({"project_id":project.id}), |_| {})?
        .workspace
        .unwrap();
    let run = reopened
        .current_project
        .as_ref()
        .unwrap()
        .latest()
        .unwrap()
        .clone();
    let root = reopened.active_summary().unwrap().path.clone();
    let sounds = run["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["output_format"] == "wav")
        .collect::<Vec<_>>();
    assert_eq!(sounds.len(), 2, "{:?}", run.get("errors"));
    let sound = |i: usize| {
        textflow_core::preview_voice(
            &root,
            &run,
            sounds[i]["output_files"][0].as_str().unwrap(),
            &Default::default(),
        )
    };
    assert_eq!(sounds[0]["speech"]["source_rows"], json!([1, 3]));
    let first = sound(0)?;
    assert!(first.starts_with(b"RIFF") && first[44..].iter().any(|x| *x != 0));
    assert!(sound(1)?.len() < first.len());
    let preview = textflow_core::speech::preview(
        "银行门口的行人。\n今天读了十二篇文章。".into(),
        1.,
        &Default::default(),
    )?;
    assert_eq!(preview.len(), first.len());
    assert!(preview == first);
    let line = "银行门口的行人。\n今天读了十二篇文章。";
    let narration = |speed| textflow_core::speech::narrate(line.into(), speed, &Default::default());
    let natural = narration(1.2)?;
    assert!(natural.len() < first.len() * 9 / 10);
    assert!(natural == narration(1.2)?);
    assert!(narration(1.)? != first);
    textflow_core::speech::check_wave(&natural)?;
    let mut edited = run.clone();
    edited["artifacts"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|a| a["output_format"] == "wav")
        .unwrap()["speech"]["speed"] = json!(2.);
    assert!(
        textflow_core::preview_voice(
            &root,
            &edited,
            sounds[0]["output_files"][0].as_str().unwrap(),
            &Default::default()
        )
        .is_err()
    );
    graph.node_mut(&x).unwrap().config["speech_speed"] = json!(1.25);
    graph.node_mut(&y).unwrap().config["speech_voice"] = json!("kokoro_male");
    execute(
        &mut session,
        reopened.current_project.as_ref().unwrap(),
        &graph,
    )?;
    let latest = session
        .execute(OpenProject, &json!({"project_id":project.id}), |_| {})?
        .workspace
        .unwrap();
    let next = latest.current_project.as_ref().unwrap().latest().unwrap();
    let changed = next["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["node_id"] == x && item["output_format"] == "wav")
        .unwrap();
    assert_eq!(changed["speech"]["speed"], 1.25);
    let kokoro = next["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["node_id"] == y && r["output_format"] == "wav")
        .unwrap();
    assert_eq!(kokoro["speech"]["model"], "kokoro-zh");
    assert_eq!(kokoro["speech"]["speaker"], "zm_011");
    assert_eq!(kokoro["speech"]["source_rows"], json!([1, 3]));
    assert_ne!(
        sounds[1]["speech"]["model_sha256"],
        kokoro["speech"]["model_sha256"]
    );
    let stored = textflow_core::preview_voice(
        &root,
        next,
        kokoro["output_files"][0].as_str().unwrap(),
        &Default::default(),
    )?;
    assert!(stored != sound(1)?);
    textflow_core::speech::check_wave(&stored)?;
    assert!(
        changed["speech"]["samples"].as_u64().unwrap()
            < sounds[0]["speech"]["samples"].as_u64().unwrap()
    );
    graph.node_mut(&y).unwrap().config["speech_voice"] = json!("kokoro_v1_zf_xiaobei");
    execute(
        &mut session,
        latest.current_project.as_ref().unwrap(),
        &graph,
    )?;
    let saved = session
        .execute(OpenProject, &json!({"project_id":project.id}), |_| {})?
        .workspace
        .unwrap();
    let original = saved.current_project.as_ref().unwrap().latest().unwrap();
    let item = original["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["node_id"] == y && a["output_format"] == "wav")
        .unwrap();
    assert_eq!(item["speech"]["model"], "kokoro-v1");
    assert_eq!(item["speech"]["speaker"], "zf_xiaobei");
    assert_eq!(item["speech"]["source_rows"], json!([1, 3]));
    assert_ne!(
        item["speech"]["model_sha256"],
        kokoro["speech"]["model_sha256"]
    );
    let wav = textflow_core::preview_voice(
        &root,
        original,
        item["output_files"][0].as_str().unwrap(),
        &Default::default(),
    )?;
    textflow_core::speech::check_wave(&wav)?;
    assert!(wav != stored);
    let request =
        json!({"scope":"speech","formats":["wav"],"run_id":run["run_id"],"project_id":project.id});
    let copy = session.call(ExportProject, &request, |_| {})?;
    assert_eq!(copy["files"].as_array().unwrap().len(), 2);
    assert_eq!(
        std::fs::read(copy["files"][0]["path"].as_str().unwrap())?,
        first
    );
    std::fs::write(
        root.join(sounds[0]["output_files"][0].as_str().unwrap()),
        vec![0; first.len()],
    )?;
    assert!(sound(0).is_err());
    assert!(session.call(ExportProject, &request, |_| {}).is_err());
    Ok(())
}

#[test]
#[ignore = "requires a user-only speech model library and debug worker without a bundle"]
fn speech_incomplete_and_cancelled() -> Result<()> {
    use std::{fs, path::PathBuf};
    use textflow_core::engine::RunControl;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("lvdou-tts");
    fs::create_dir(&dir)?;
    let src = PathBuf::from(std::env::var_os("TEXTFLOW_MODEL_DIR").unwrap()).join("lvdou-tts");
    let path = tmp.path().join("test.wav");
    let control = RunControl::watched().with_model_store(tmp.path().to_owned(), false);
    control.start();
    for name in ["textflow-model.json", "lvdou.lvd", "g2p.wasm"] {
        fs::copy(src.join(name), dir.join(name))?;
    }
    for corrupt in [false, true] {
        if corrupt {
            let mut truncated = fs::read(src.join("g2p.zg2u"))?;
            truncated[0] ^= 1;
            fs::write(dir.join("g2p.zg2u"), truncated)?;
        }
        let error = textflow_core::speech::save("你好".into(), 1., &path, &control).unwrap_err();
        assert!(format!("{error:#}").contains("模型中心"), "{error:#}");
        assert!(!path.exists());
    }
    fs::copy(src.join("g2p.zg2u"), dir.join("g2p.zg2u"))?;
    let text = "2026 年第 3 期，分析记录".repeat(9);
    let audio = textflow_core::speech::preview(text.clone(), 1.05, &control)?;
    textflow_core::speech::check_wave(&audio)?;
    let stop = control.clone();
    let cancel = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(80));
        assert!(stop.request_stop());
    });
    let output = textflow_core::speech::save(text.repeat(70), 1., &path, &control);
    cancel.join().unwrap();
    assert!(output.is_err());
    assert_eq!(tmp.path().read_dir()?.count(), 1);
    Ok(())
}

#[test]
#[ignore = "requires packaged Kokoro and TEXTFLOW_INFER_BIN"]
fn kokoro_stream_switch_cancel_and_reuse() -> Result<()> {
    use textflow_core::speech::{Voice, check_wave, stream};
    let text = "欢迎使用。现在可以创建项目。";
    let sample = |voice: Voice| -> Result<Vec<Vec<u8>>> {
        let mut frames = vec![];
        stream(
            if voice.english() {
                "Welcome to TextFlow. Try it now!".into()
            } else {
                text.into()
            },
            1.2,
            voice,
            &Default::default(),
            |wav| {
                check_wave(wav)?;
                frames.push(wav.to_vec());
                Ok(())
            },
        )?;
        assert_eq!(frames.len(), 2);
        Ok(frames)
    };
    let a = sample(Voice::KokoroFemale)?;
    assert_ne!(a, sample(Voice::KokoroMale)?);
    let mut english = std::collections::HashSet::new();
    for voice in [
        Voice::KokoroMaple,
        Voice::KokoroSol,
        Voice::KokoroMichael,
        Voice::KokoroFenrir,
    ] {
        assert!(voice.english());
        let audio = sample(voice)?;
        assert!(english.insert(audio));
    }
    let michael = sample(Voice::KokoroMichael)?;
    assert!(english.contains(&michael));
    for name in [
        "kokoro_v1_am_michael",
        "kokoro_v1_bf_emma",
        "kokoro_v1_zf_xiaoxiao",
    ] {
        assert!(english.insert(sample(Voice::parse(name).unwrap())?));
    }
    assert!(michael == sample(Voice::KokoroMichael)?);
    let mut calls = 0;
    let err = stream(
        text.into(),
        1.2,
        Voice::KokoroMale,
        &Default::default(),
        |_| {
            calls += 1;
            anyhow::bail!("stop after first phrase")
        },
    )
    .unwrap_err();
    assert_eq!(calls, 1);
    assert!(err.to_string().contains("stop after first phrase"));
    assert!(sample(Voice::KokoroFemale)? == a);
    Ok(())
}
