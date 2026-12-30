use super::*;
use textflow_core::workflow::{Component, ComponentField, Position, PublishedComponent, RECIPES};

fn publish(
    c: &mut Case,
    group: &Component,
    title: &str,
    advance: bool,
) -> Result<PublishedComponent> {
    let (package, _) = c.g.component_package(&c.ws, group, title, advance)?;
    let parent = if advance {
        group.library.as_ref().map(|link| &link.release)
    } else {
        None
    };
    let reply = c.session.execute(
        SaveComponentVersion,
        &json!({"package":package,"parent":parent}),
        |_| {},
    )?;
    Ok(serde_json::from_value(reply.value["record"].clone())?)
}

#[test]
fn library_versions_pin_compatible_instances_and_never_capture_their_input() -> Result<()> {
    let mut c = Case::new()?;
    let source = c.node(
        "table_input",
        json!({"table_text":"term,tf\none,3\ntwo,2\nthree,1"}),
    );
    let map = c.node("map_terms", json!({}));
    let cloud = c.node("word_cloud", json!({}));
    let rank = c.node("ranking_chart", json!({}));
    c.wire(&source, &map)?;
    for chart in [&cloud, &rank] {
        c.edge(&map, "weighted_terms", chart, "terms_in")?;
    }
    let all = c.g.group("不可发布", &[source.clone(), map.clone()])?;
    assert!(c.g.component_package(&c.ws, &all, "模板", false).is_err());
    c.g.ungroup(&all.id)?;
    let part =
        c.g.group("一表两图", &[map.clone(), cloud.clone(), rank.clone()])?;
    let params = [(&cloud, "view_limit"), (&rank, "palette")]
        .map(|(n, k)| ComponentField {
            node: n.clone(),
            key: k.into(),
        })
        .to_vec();
    let (g, part) = c.g.change_controls(&c.ws, &part, params)?;
    c.g = g;
    let a = publish(&mut c, &part, "两幅图", false)?;
    assert_eq!(a.release.version, 1);
    assert!(!serde_json::to_string(&a)?.contains("one,3"));
    let (g, pinned) = c.g.mark_published(&c.ws, &part, &a)?;
    c.g = g;
    let old = c.g.clone();
    assert!(
        c.g.adjust_component(&c.ws, &pinned, &["2".into(), "没这个选项".into()])
            .is_err()
    );
    assert_eq!(c.g, old);
    c.g =
        c.g.adjust_component(&c.ws, &pinned, &["2".into(), "earth".into()])?;
    assert_eq!(c.g.node(&cloud).unwrap().config["view_limit"], 2);
    let b = publish(&mut c, &pinned, "两幅图", true)?;
    assert_eq!(b.release.version, 2);
    assert!(publish(&mut c, &pinned, "冲突", true).is_err());
    let (g, part) = c.g.mark_published(&c.ws, &pinned, &b)?;
    c.g = g;
    c.run()?;
    c.open()?;
    assert_eq!(c.ws.workflow().unwrap().components(), vec![part.clone()]);
    assert_eq!(c.stored("term_cloud")?.len(), 2);
    let collected = c
        .session
        .execute(ListComponentVersions, &json!({}), |_| {})?
        .value;
    assert_eq!(rows(&collected["versions"]).len(), 2);
    assert!(collected["versions"][0]["package"].is_null());
    let reply = c
        .session
        .execute(LoadComponentVersion, &json!({"release":a.release}), |_| {})?
        .value;
    let saved: PublishedComponent = serde_json::from_value(reply["record"].clone())?;
    assert_eq!(a, saved);
    let (g, copy) =
        c.g.insert_published(&c.ws, &a, Position { x: 400., y: 800. })?;
    c.g = g;
    assert_ne!(copy.controls[0].node, cloud);
    let mut corrupt = b.clone();
    corrupt.package.fragment.nodes[0].config["extra"] = true.into();
    assert!(
        c.g.insert_published(&c.ws, &corrupt, Position::default())
            .is_err()
    );
    let consumer = copy.nodes[0].clone();
    c.wire(&source, &consumer)?;
    let wires = c.g.edges.clone();
    let local = c.g.switch_component(&c.ws, &copy, &b, true)?;
    assert!(local.differences.is_empty());
    let update = c.g.switch_component(&c.ws, &copy, &b, false)?;
    assert_eq!(update.differences.len(), 2);
    assert_eq!(update.graph.edges, wires);
    assert_eq!(update.group.nodes, copy.nodes);
    assert_eq!(
        update.graph.node(&copy.controls[0].node).unwrap().config["view_limit"],
        2
    );
    c.g = update.graph;
    c.run()?;
    assert_eq!(c.stored("term_cloud__2")?.len(), 2);
    let older = c.g.switch_component(&c.ws, &update.group, &a, false)?;
    c.g = older.graph;
    c.run()?;
    assert_eq!(c.stored("term_cloud__2")?.len(), 3);
    assert_eq!(c.stored("term_cloud")?.len(), 2);
    Ok(())
}

#[test]
fn library_reuses_roots_and_maps_fields_by_instance_not_kind() -> Result<()> {
    let mut c = Case::new()?;
    let (flow, part) = c.g.insert_recipe(&c.ws, &RECIPES[0], Position::default())?;
    c.g = flow;
    let package = publish(&mut c, &part, "词频", false)?;
    let (g, inserted) = c.g.insert_published(&c.ws, &package, Position::default())?;
    c.g = g;
    assert_eq!(
        c.g.nodes
            .iter()
            .filter(|n| n.node_type == "corpus_input")
            .count(),
        1
    );
    let saved = publish(&mut c, &inserted, "复用语料", true)?;
    assert_eq!(saved.package.fragment.nodes.len(), part.nodes.len());
    let changed = c.g.switch_component(&c.ws, &inserted, &saved, false)?;
    assert_eq!(changed.graph.edges, c.g.edges);
    assert_eq!(changed.graph.nodes, c.g.nodes);
    Ok(())
}
