use super::*;
use textflow_core::table::profile::Profile;
fn request(c: &Case, key: &str) -> Value {
    let r = c.last();
    let a = rows(&r["artifacts"])
        .iter()
        .find(|a| a["result_key"] == key)
        .unwrap();
    json!({"project_id":c.pid,"artifact_id":a["artifact_id"],"run_id":r["run_id"],"result_key":key})
}
fn exec(c: &mut Case, p: &Value) -> Result<Profile> {
    let r = c.session.execute(ProfileArtifact, p, |_| {})?;
    assert!(r.workspace.is_none());
    Ok(serde_json::from_value(r.value)?)
}
#[test]
fn profiles_read_complete_history_and_follow_the_instance_after_sibling_removal() -> Result<()> {
    let mut c = Case::new()?;
    let mut text = "term,tf,df,group\n".to_owned();
    for i in 0..141 {
        text.push_str(&format!(
            "t{i},{},2,{}\n",
            i + 1,
            if i == 140 { "" } else { "A" }
        ));
    }
    let input = c.node("table_input", json!({"table_text":text}));
    let first = c.node("map_terms", json!({"weight_field":"df"}));
    let second = c.node("map_terms", json!({"weight_field":"tf"}));
    c.wire(&input, &first)?;
    c.wire(&input, &second)?;
    c.run()?;
    let key = c.g.node(&input).unwrap().outputs[0].port_id.clone();
    let source = request(&c, &key);
    let data = exec(&mut c, &source)?;
    assert_eq!(data.rows, 141);
    let group = data.columns.iter().find(|col| col.name == "group").unwrap();
    assert_eq!((group.missing, group.text, group.distinct), (1, 140, 1));
    let (old, chosen, other, wrong) = {
        let (a, b) = (
            request(&c, "weighted_terms"),
            request(&c, "weighted_terms__2"),
        );
        let uid = |v: &Value| {
            rows(&c.last()["artifacts"])
                .iter()
                .find(|r| r["artifact_id"] == v["artifact_id"])
                .unwrap()["node_id"]
                .clone()
        };
        if uid(&a) == second {
            (a, second, first, b)
        } else {
            (b, second, first, a)
        }
    };
    let original = exec(&mut c, &old)?;
    assert!(original.previous.is_none());
    let weight = |p: &Profile| {
        p.columns
            .iter()
            .find(|c| c.name == "weight")
            .unwrap()
            .max
            .unwrap()
    };
    assert_eq!(weight(&original), 141.);
    c.g.remove(&other);
    c.g.node_mut(&chosen).unwrap().config["weight_field"] = "df".into();
    c.run()?;
    c.open()?;
    let mut now = request(&c, "weighted_terms");
    let current = exec(&mut c, &now)?;
    assert_eq!(weight(&current), 2.);
    assert_eq!(current.previous.as_deref(), old["artifact_id"].as_str());
    now["compare_with"] = wrong["artifact_id"].clone();
    assert!(exec(&mut c, &now).is_err());
    now["compare_with"] = old["artifact_id"].clone();
    let pair = exec(&mut c, &now)?;
    let before = pair.baseline.unwrap();
    assert_eq!(before.run_id, old["run_id"]);
    assert_eq!(weight(&before), 141.);
    assert_eq!(weight(&exec(&mut c, &old)?), 141.);
    now["artifact_id"] = old["artifact_id"].clone();
    assert!(exec(&mut c, &now).is_err());
    Ok(())
}
