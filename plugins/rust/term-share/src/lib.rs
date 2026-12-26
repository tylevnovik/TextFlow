//! Attach after frequency statistics. The denominator includes all input
//! rows, even those filtered out by this node.
use textflow_plugin::{Value, json, table_plugin};
table_plugin!(
    json!({
        "id":"studio.term-share", "name":"词频占比", "version":"1.0.0",
        "description":"接入词频统计表，按最低词频筛选。占比的分母是筛选前表中全部词频之和。",
        "params":[
            {"key":"min_tf","label":"最低词频","kind":"number","default":2},
            {"key":"show_count","label":"显示词频","kind":"bool","default":true}
        ]
    }),
    run
);

fn run(rows: &[Value], params: &Value) -> textflow_plugin::Result {
    let min = params["min_tf"].as_u64().ok_or("最低词频需要非负整数")?;
    let mut total = 0_u64;
    for r in rows {
        if !r["term"].is_string() {
            return Err("请连接有 term 列的词频统计表".into());
        }
        total = total
            .checked_add(r["tf"].as_u64().ok_or("词频表缺少非负整数列 tf")?)
            .ok_or("词频总数过大")?;
    }
    let mut out = Vec::new();
    for r in rows {
        let tf = r["tf"].as_u64().unwrap();
        if tf < min {
            continue;
        }
        let mut row = json!({"term":r["term"],"share_percent":((tf as f64*10000.)/total.max(1)as f64).round()/100.});
        if params["show_count"] == true {
            row["tf"] = r["tf"].clone()
        }
        out.push(row);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn denominator_precedes_threshold() {
        let input = json!([{"term":"河","tf":3},{"term":"桥","tf":1}]);
        let r = run(
            input.as_array().unwrap(),
            &json!({"min_tf":2,"show_count":false}),
        )
        .unwrap();
        assert_eq!(r, vec![json!({"term":"河","share_percent":75.0})]);
        assert!(run(&[json!({"tf":1})], &json!({"min_tf":1})).is_err());
        assert!(run(&[], &json!({"min_tf":-1})).is_err());
    }
}
