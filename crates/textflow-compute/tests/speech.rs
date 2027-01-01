use anyhow::Result;
use serde_json::json;
use textflow_compute::{RunControl, speech};
use textflow_files::Sheet;

#[test]
fn invalid_or_cancelled_speech_never_publishes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("speech.wav");
    let cfg = json!({"speech_column":"text"});
    for value in [
        json!(null),
        json!(42),
        json!(" "),
        json!("你".repeat(22000)),
    ] {
        let rows = [json!({"text":value})];
        let sheet = Sheet::json("table", "表", &rows)?;
        assert!(speech::export(&sheet, &cfg, &path, &Default::default()).is_err());
    }
    let rows = [json!({"text":"你好"})];
    let sheet = Sheet::json("table", "表", &rows)?;
    for invalid in [
        json!({}),
        json!({"speech_column":"missing"}),
        json!({"speech_column":"text","speech_voice":"fake"}),
        json!({"speech_column":"text","speech_voice":false}),
        json!({"speech_column":"text","speech_speed":0.49}),
        json!({"speech_column":"text","speech_speed":2.01}),
        json!({"speech_column":"text","speech_speed":"1"}),
    ] {
        assert!(speech::export(&sheet, &invalid, &path, &Default::default()).is_err());
    }
    let stopped = RunControl::watched();
    stopped.start();
    assert!(stopped.request_stop());
    assert!(
        speech::export(&sheet, &cfg, &path, &stopped)
            .unwrap_err()
            .is::<textflow_compute::Stopped>()
    );
    assert_eq!(dir.path().read_dir()?.count(), 0);
    Ok(())
}
