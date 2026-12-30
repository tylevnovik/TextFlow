use super::*;

pub(super) fn append(a: &Frame, b: &Frame, cfg: &Value, control: &RunControl) -> Result<Frame> {
    let mut columns = a.columns.clone();
    let union = cfg["align"] == "union";
    ensure!(
        union
            || (a.columns.len() == b.columns.len()
                && a.columns.iter().all(|k| b.columns.contains(k))),
        "两表字段不一致，请先映射字段或选择按列名补空值"
    );
    for col in &b.columns {
        if !columns.contains(col) {
            columns.push(col.clone());
        }
    }
    let source = text(cfg, "source_field");
    if !source.is_empty() {
        fresh(&mut columns, source)?;
    }
    capacity(a.rows.len() + b.rows.len(), columns.len())?;
    let mut out = empty(columns);
    for (slot, frame) in [(0, a), (1, b)] {
        for (i, r) in frame.rows.iter().enumerate() {
            check_step(control, i)?;
            let mut row = cols(r, &out.columns);
            if !source.is_empty() {
                row.insert(
                    source.to_string(),
                    json!(if slot == 0 { "left" } else { "right" }),
                );
            }
            out.push(Value::Object(row), vec![Origin(slot, i)])?;
        }
    }
    out.audit = json!({"alignment":if union{"union"}else{"strict"}});
    Ok(out)
}

pub(super) fn subset(a: &Frame, b: &Frame, cfg: &Value, control: &RunControl) -> Result<Frame> {
    let left = text(cfg, "field");
    let right = text(cfg, "right_field");
    a.require(left)?;
    b.require(right)?;
    let mut index = HashMap::new();
    let mut duplicates = 0;
    for (i, r) in b.rows.iter().enumerate() {
        check_step(control, i)?;
        if !missing(&r[right]) && index.insert(&r[right], i).is_some() {
            duplicates += 1;
        }
    }
    let exclude = cfg["membership"] == "exclude";
    let mut out = empty(a.columns.clone());
    for (i, r) in a.rows.iter().enumerate() {
        check_step(control, i)?;
        let hit = index.get(&r[left]);
        if hit.is_some() != exclude {
            let mut origins = vec![Origin(0, i)];
            if let Some(&j) = hit {
                origins.push(Origin(1, j));
            }
            out.push(r.clone(), origins)?;
        }
    }
    out.audit = json!({"right_unique_keys":index.len(),"right_duplicate_keys":duplicates,
        "excluded_count":a.rows.len()-out.rows.len(),"membership":text(cfg,"membership")});
    Ok(out)
}

pub(super) fn join(a: &Frame, b: &Frame, cfg: &Value, control: &RunControl) -> Result<Frame> {
    let mut keys = list(cfg, "join_keys");
    if keys.is_empty() {
        keys = list(cfg, "join_keys_text");
    }
    ensure!(!keys.is_empty(), "请指定连接键");
    names(a, &keys)?;
    names(b, &keys)?;
    let mut columns = a.columns.clone();
    let mut extra = vec![];
    for name in &b.columns {
        if keys.contains(name) {
            continue;
        }
        let mut dest = name.clone();
        while columns.contains(&dest) {
            dest.push_str("_right");
        }
        fresh(&mut columns, &dest)?;
        extra.push((name, dest));
    }
    let (keep_left, keep_right) = match text(cfg, "join_type") {
        "left" => (true, false),
        "right" => (false, true),
        "inner" => (false, false),
        "outer" => (true, true),
        _ => bail!("请检查连接方式"),
    };
    // Count multiplicities without first expanding the cross product. Empty keys
    // do not match each other, so missing identifiers never imply identity.
    let mut index = HashMap::<Vec<&Value>, Vec<usize>>::new();
    let mut missing_right = 0;
    for (i, r) in b.rows.iter().enumerate() {
        check_step(control, i)?;
        let k = key(r, &keys);
        if k.iter().any(|v| missing(v)) {
            missing_right += 1;
            continue;
        }
        index.entry(k).or_default().push(i);
    }
    let mut matched = HashSet::new();
    let (mut missing_left, mut estimate, mut unmatched_left, mut matched_right) =
        (0, 0usize, 0usize, 0usize);
    for (i, r) in a.rows.iter().enumerate() {
        check_step(control, i)?;
        let k = key(r, &keys);
        if k.iter().any(|v| missing(v)) {
            missing_left += 1;
        }
        if let Some(ids) = index.get(&k) {
            estimate = estimate.saturating_add(ids.len());
            if matched.insert(k) {
                matched_right += ids.len();
            }
        } else {
            unmatched_left += 1;
        }
    }
    let unmatched_right = b.rows.len() - matched_right;
    if keep_left {
        estimate = estimate.saturating_add(unmatched_left);
    }
    if keep_right {
        estimate = estimate.saturating_add(unmatched_right);
    }
    capacity(estimate, columns.len())?;
    let mut pairs = Vec::with_capacity(estimate);
    let mut used = vec![false; b.rows.len()];
    for (i, r) in a.rows.iter().enumerate() {
        check_step(control, i)?;
        if let Some(ids) = index.get(&key(r, &keys)) {
            for &j in ids {
                used[j] = true;
                pairs.push((Some(i), Some(j)));
            }
        } else if keep_left {
            pairs.push((Some(i), None));
        }
    }
    if keep_right {
        for (j, used) in used.into_iter().enumerate() {
            if !used {
                pairs.push((None, Some(j)));
            }
        }
        if !keep_left {
            pairs.sort_by_key(|p| p.1);
        }
    }
    ensure!(pairs.len() == estimate, "连接行数与预估不同");
    let mut out = empty(columns);
    for (i, (l, r)) in pairs.into_iter().enumerate() {
        check_step(control, i)?;
        let mut row = Map::new();
        for name in &a.columns {
            let cell = l
                .map(|j| &a.rows[j][name])
                .or_else(|| r.filter(|_| keys.contains(name)).map(|j| &b.rows[j][name]));
            row.insert(name.clone(), cell.cloned().unwrap_or_default());
        }
        for (name, t) in &extra {
            row.insert(
                t.clone(),
                r.map(|j| b.rows[j][*name].clone()).unwrap_or_default(),
            );
        }
        let origins = l
            .map(|j| Origin(0, j))
            .into_iter()
            .chain(r.map(|j| Origin(1, j)))
            .collect();
        out.push(Value::Object(row), origins)?;
    }
    out.audit = json!({"join_keys":keys,"estimated_rows":estimate,"unmatched_left":unmatched_left,
        "unmatched_right":unmatched_right,"missing_left":missing_left,"missing_right":missing_right,
        "right_duplicates":b.rows.len()-index.len()-missing_right,"nulls_match":false});
    Ok(out)
}
