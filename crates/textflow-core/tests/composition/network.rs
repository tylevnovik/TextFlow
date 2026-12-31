use super::*;
use textflow_core::{figure::scene, workflow::Target};

#[test]
fn fixed_vertices_and_edge_contributors_are_distinct_across_reopen() -> Result<()> {
    let mut c = Case::new()?;
    let edges = c.node(
        "table_input",
        json!({"table_text":"source,target,wt\n001,002,2\n002,001,3\n003,001,4\n002,002,1"}),
    );
    let vertices=c.node("table_input",json!({"table_text":"name,category,size,x,y\n003,乙,1,0.6,0.4\n001,甲,8,0.2,0.8\n002,丙,4,0.9,0.7"}));
    let g = c.node(
        "edge_graph",
        json!({"direction":"undirected","weight_field":"wt","loop_mode":"drop"}),
    );
    let plot=c.node("network_chart",json!({"plot_mode":"fixed","vertex_id_field":"name","vertex_group_field":"category","vertex_size_field":"size","vertex_extent":"unit"}));
    c.wire(&edges, &g)?;
    c.wire(&g, &plot)?;
    assert!(c.ws.inspect_workflow(&c.g).is_err());
    c.edge(&vertices, "source_rows", &plot, "vertices_in")?;
    let b = c.ws.inspect_workflow(&c.g).unwrap();
    assert_eq!(b.bindings.nodes[&plot].inputs.len(), 2);
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "completed", "{}", c.last()["errors"]);
    let fig = c.stored("network_plot")?;
    let edge = &fig[0];
    assert_eq!(edge["label"], "001");
    assert_eq!(edge["series"], "002");
    assert_eq!(edge["source_x"], 0.2);
    assert_eq!(edge["target_y"], 0.7);
    assert_eq!(edge["source_value"], 8.);
    assert_eq!(edge["source_group"], "甲");
    assert_eq!(edge["target_group"], "丙");
    assert_eq!(edge["source_degree"], 2);
    let all = scene::preview("network_plot", &fig)?;
    let one = scene::preview("network_plot", &fig[1..])?;
    assert_eq!(all.marks.len(), 2);
    assert_eq!(all.marks[1].x, one.marks[0].x);
    assert_eq!(all.marks[1].y, one.marks[0].y);
    let mut query = json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":"network_plot","index":0});
    let proof = c.session.execute(TraceEvidence, &query, |_| {})?.value;
    assert_eq!(proof["has_vertices"], true);
    assert_eq!(proof["row_count"], 2);
    assert!(
        rows(&proof["steps"])
            .iter()
            .all(|s| s["key"] != "source_rows__2")
    );
    query["mode"] = "upstream".into();
    let table = c.session.execute(TraceEvidence, &query, |_| {})?.value;
    assert_eq!(table["row_count"], 1);
    assert_eq!(table["rows"][0]["weight"], 5.);
    query["mode"] = "vertex_rows".into();
    let table = c.session.execute(TraceEvidence, &query, |_| {})?.value;
    assert_eq!(table["row_count"], 2);
    assert_eq!(table["rows"][0]["name"], "001");
    assert_eq!(table["rows"][1]["name"], "002");
    query["sha256"] = table["sha256"].clone();
    c.session.execute(PinEvidence, &query, |_| {})?;
    c.g.node_mut(&vertices).unwrap().config["table_text"] =
        "name,category,size,x,y\n003,乙,4,0.6,0.4\n001,甲,8,0.2,0.8\n001,丙,4,0.9,0.7".into();
    c.run()?;
    assert_eq!(c.last()["status"], "partial");
    assert!(c.last().to_string().contains("出现多次"));
    assert_eq!(
        c.session.execute(TraceEvidence, &query, |_| {})?.value["sha256"],
        table["sha256"]
    );
    Ok(())
}

#[test]
fn ntrs_edge_network_reuses_partition_and_preserves_geometry_in_slices() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let draft = c.ws.workflow().unwrap();
    let n = draft
        .nodes
        .iter()
        .find(|n| n.outputs.iter().any(|p| p.port_id == "graph_edge_table"))
        .unwrap();
    let id = n.node_id.clone();
    c.g = draft.for_targets(&[Target::new(n, "graph_edge_table")])?;
    let graph=c.node("edge_graph",json!({"direction":"undirected","from_field":"term_a","to_field":"term_b","weight_field":"weight"}));
    let group = c.node(
        "graph_partition",
        json!({"community_method":"greedy_modularity"}),
    );
    let plot = c.node("network_chart", json!({"plot_labels":true}));
    c.edge(&id, "graph_edge_table", &graph, "table_in")?;
    c.wire(&graph, &group)?;
    c.wire(&graph, &plot)?;
    let wires = c.g.wiring(&c.ws);
    assert!(
        !wires
            .automatic
            .iter()
            .any(|e| e.to_node == plot && e.to_port == "vertices_in")
    );
    c.edge(&group, "relation_groups", &plot, "vertices_in")?;
    let svg = c.node("save_svg", json!({}));
    c.edge(&plot, "network_plot", &svg, "render_in")?;
    c.run()?;
    assert_eq!(c.last()["status"], "completed", "{}", c.last()["node_runs"]);
    let members = c.stored("relation_groups")?;
    let plot_rows = c.stored("network_plot")?;
    let details = &c.last()["execution_plan"]["operations"][format!("@{plot}")]["details"];
    assert_eq!(details["matched_vertices"], members.len());
    assert_eq!(plot_rows.len(), 17);
    eprintln!(
        "NASA edges {} members {} groups {} overlap {}",
        plot_rows.len(),
        members.len(),
        details["group_count"],
        details["overlapping_vertices"]
    );
    for edge in &plot_rows {
        for (side, id) in [("source", "label"), ("target", "series")] {
            let item = members.iter().find(|r| r["object_id"] == edge[id]).unwrap();
            assert_eq!(
                edge[format!("{side}_group")],
                item["group_id"].as_u64().unwrap().to_string()
            );
        }
    }
    let whole = scene::preview("network_plot", &plot_rows)?;
    let single = scene::preview("network_plot", &plot_rows[1..2])?;
    assert_eq!(whole.marks[1].x, single.marks[0].x);
    assert_eq!(whole.marks[1].y, single.marks[0].y);
    let run = c.last()["run_id"].clone();
    let proof=c.session.execute(TraceEvidence,&json!({"project_id":c.pid,"run_id":run,"result_key":"network_plot","mode":"vertex_rows","indices":[0,0,0]}),|_|{})?.value;
    assert_eq!(proof["row_count"], 2);
    assert_eq!(proof["steps"][0]["key"], "relation_groups");
    c.g.node_mut(&plot).unwrap().config["palette"] = "earth".into();
    c.run()?;
    assert_eq!(c.last()["execution_plan"]["analysis_reuse_source"], run);
    let updated = c.stored("network_plot")?;
    for (before, after) in plot_rows.iter().zip(&updated) {
        for k in [
            "source_x",
            "source_y",
            "source_class",
            "target_x",
            "target_y",
            "target_class",
        ] {
            assert_eq!(before[k], after[k]);
        }
    }
    Ok(())
}
