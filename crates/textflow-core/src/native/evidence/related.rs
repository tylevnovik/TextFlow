//! Link two views inside a run through the closest shared archived rows.
//! Row numbers alone, equal labels and current document IDs are never a join.
use super::*;
use std::collections::BTreeSet;

fn chart(key: &str) -> bool {
    matches!(result_base(key), "term_cloud" | "term_ranking")
        || textflow_files::figure::scene::family(result_base(key)).is_some()
}
struct Alignment<'a> {
    db: &'a Connection,
    run: &'a Value,
    maps: HashMap<String, LinkMap>,
    remaining: usize,
    control: &'a RunControl,
}
impl Alignment<'_> {
    fn ensure_links(&mut self, key: &str) -> Result<()> {
        if self.maps.contains_key(key) {
            return Ok(());
        }
        self.control.check()?;
        let map = if let Some(a) = header(self.run, key).filter(|a| a["has_origins"] == true) {
            let map = links(self.db, self.run, a)?;
            let cost = map.1.len() + map.1.iter().map(Vec::len).sum::<usize>();
            self.remaining = self
                .remaining
                .checked_sub(cost)
                .context("跨图来源超过处理上限，请先缩小输入范围")?;
            map
        } else {
            (vec![], vec![])
        };
        self.maps.insert(key.into(), map);
        Ok(())
    }
    fn upstream(&mut self, start: &str, selected: Ids) -> Result<HashMap<String, Ids>> {
        let mut known = HashMap::<String, Ids>::new();
        let mut todo = VecDeque::from([(start.to_owned(), selected)]);
        let mut budget = MAX_LINKS;
        while let Some((key, mut indices)) = todo.pop_front() {
            self.ensure_links(&key)?;
            let new = !known.contains_key(&key);
            let seen = known.entry(key.clone()).or_default();
            indices.retain(|i| seen.insert(*i));
            if indices.is_empty() && !new {
                continue;
            }
            let (inputs, links) = &self.maps[&key];
            if inputs.is_empty() {
                continue;
            }
            let mut hits = vec![Ids::new(); inputs.len()];
            for i in indices {
                for &Origin(slot, row) in links.get(i).context("来源行号和产物不符")? {
                    budget = budget.checked_sub(1).context("跨图来源过多")?;
                    hits.get_mut(slot as usize)
                        .context("上游端口不符")?
                        .insert(row);
                }
            }
            todo.extend(inputs.iter().cloned().zip(hits));
        }
        Ok(known)
    }
    fn related(&mut self, start: &str, ids: Ids, target: &str) -> Result<(Ids, BTreeSet<String>)> {
        let mut known = self.upstream(start, ids)?;
        let mut common = BTreeSet::new();
        let mut visiting = BTreeSet::new();
        let mut todo = vec![(target.to_owned(), false)];
        while let Some((key, done)) = todo.pop() {
            if known.contains_key(&key) {
                if !visiting.contains(&key) {
                    common.insert(key);
                }
                continue;
            }
            if !done {
                self.ensure_links(&key)?;
                ensure!(visiting.insert(key.clone()), "归档来源中出现循环");
                todo.push((key.clone(), true));
                todo.extend(self.maps[&key].0.iter().map(|name| (name.clone(), false)));
                continue;
            }
            let (inputs, links) = &self.maps[&key];
            let mut found = Ids::new();
            for (i, row) in links.iter().enumerate() {
                for &Origin(slot, id) in row {
                    let parent = inputs.get(slot as usize).context("关联端口越界")?;
                    if known.get(parent).context("上游顺序异常")?.contains(&id) {
                        found.insert(i);
                        break;
                    }
                }
            }
            known.insert(key, found);
        }
        Ok((known.remove(target).unwrap_or_default(), common))
    }
}

pub(super) fn trace(
    db: &Connection,
    run: &Value,
    p: &Value,
    ids: Ids,
    control: &RunControl,
) -> Result<Value> {
    let key = field(p, "result_key");
    let target = field(p, "target_key");
    let a = header(run, target).context("原运行没有保存这张图的结果表")?;
    ensure!(
        target != key && chart(target),
        "请选择本次运行中的另一张图表"
    );
    let mut lookup = Alignment {
        db,
        run,
        maps: HashMap::new(),
        remaining: MAX_LINKS * 2,
        control,
    };
    let count = ids.len();
    let (hits, common) = lookup.related(key, ids, target)?;
    ensure!(
        !common.is_empty(),
        "两张表未共享可追溯的上游行。可先用唯一标识连接结果，再分别制图。"
    );
    ensure!(
        hits.len() <= 10000
            && hits
                .last()
                .is_none_or(|&i| (i as u64) < a["row_count"].as_u64().unwrap_or_default()),
        "关联行号与归档不符"
    );
    Ok(
        json!({"project_id":p["project_id"],"query":{"mode":"related","result_key":key,"run_id":run["run_id"],"target_key":target,"target_artifact":a["artifact_id"]},
        "indices":hits,"common":common,"selected":count,"total":a["row_count"]}),
    )
}
