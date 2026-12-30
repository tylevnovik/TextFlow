//! Compare by explicit object IDs. Withheld decisions stay in the denominator.
//! A point in a threshold sweep owns just the score tie entering there. Its
//! cumulative counts refer to all steps up to that point, including the tie.
use super::*;
struct Pair {
    actual: String,
    predicted: Option<String>,
    score: f32,
    left: usize,
    right: usize,
}
impl Pair {
    fn links(&self) -> [Origin; 2] {
        [Origin(0, self.left), Origin(1, self.right)]
    }
}
fn ratio(a: usize, b: usize) -> Option<f64> {
    if b == 0 {
        None
    } else {
        Some(a as f64 / b as f64)
    }
}
pub(super) fn compare(
    op: &Operation,
    c: &Value,
    left: &Frame,
    right: &Frame,
    control: &RunControl,
) -> Result<Frame> {
    let curve = op.kind == "class_curve";
    let id = text(c, "truth_id");
    let actual = text(c, "truth_field");
    let positive = text(c, "positive_label");
    let exact = text(c, "alignment") == "exact";
    ensure!(
        !std::ptr::eq(left, right)
            && !right
                .columns
                .iter()
                .any(|k| k == "score_id" || k == "window_evidence" || k == "decision_source"),
        "请使用独立的真值表。预测表、原判定和本次复核表不能直接当作真值。"
    );
    let mut truth = BTreeMap::new();
    for (j, r) in right.rows.iter().enumerate() {
        check_step(control, j)?;
        let doc = required(&r[id]).with_context(|| format!("真值表第 {} 行缺少编号", j + 1))?;
        let label = required(&r[actual]).with_context(|| format!("「{doc}」的真值无效"))?;
        ensure!(
            truth.insert(doc.clone(), (label, j)).is_none(),
            "真值表的「{doc}」重复，请确认每个对象只有一个真实标签"
        );
    }
    let mut used = BTreeSet::new();
    let mut classes = None;
    let mut matched = Vec::new();
    let mut absent = Vec::new();
    for (i, r) in left.rows.iter().enumerate() {
        check_step(control, i)?;
        let doc = required(&r["doc_id"])?;
        ensure!(used.insert(doc.clone()), "预测表的「{doc}」不唯一");
        let Some((label, j)) = truth.remove(&doc) else {
            absent.push(doc);
            continue;
        };
        let probabilities = probabilities(r)?;
        let labels = probabilities
            .scores
            .iter()
            .map(|(k, _)| k.clone())
            .collect::<Vec<_>>();
        ensure!(
            labels.contains(&label),
            "「{doc}」的真实标签「{label}」不在候选类别中"
        );
        ensure!(
            classes.get_or_insert_with(|| labels.clone()) == &labels,
            "预测表包含不一致的类别"
        );
        let score = if curve {
            probabilities
                .scores
                .iter()
                .find(|(k, _)| k == positive)
                .with_context(|| format!("候选类别没有「{positive}」"))?
                .1
        } else {
            0.
        };
        let predicted = if curve || r["pending"] == true {
            None
        } else {
            Some(required(&r["decision"])?)
        };
        matched.push(Pair {
            actual: label,
            predicted,
            score,
            left: i,
            right: j,
        });
    }
    ensure!(
        !exact || absent.is_empty() && truth.is_empty(),
        "预测侧有 {} 条缺真值，真值侧有 {} 条缺预测。请补齐，或明确选择只比较交集。",
        absent.len(),
        truth.len()
    );
    let labels = classes.context("没有可一一对应的预测和真值")?;
    let mut out = Frame::new(op.labels(), vec![])?;
    out.audit = json!({"alignment":text(c,"alignment"),"matched":matched.len(),"without_truth":absent.len(),
        "without_prediction":truth.len(),"unmatched_examples":absent.iter().chain(truth.keys()).take(10).collect::<Vec<_>>(),
        "excluded_count":absent.len()+truth.len(),"independent_truth":true,"labels":labels});
    if curve {
        sweep(&mut out, matched, positive, control)?
    } else {
        cells(&mut out, &matched, &labels, control)?;
    }
    Ok(out)
}
fn cells(out: &mut Frame, matched: &[Pair], labels: &[String], control: &RunControl) -> Result<()> {
    let mut cells = BTreeMap::<(&str, &str), Vec<Origin>>::new();
    let mut truth = BTreeMap::new();
    let mut predictions = BTreeMap::new();
    let mut columns = labels.to_owned();
    let mut abstained = "待确认".to_owned();
    while labels.contains(&abstained) {
        abstained.push_str("（暂缓）");
    }
    let mut decided = 0;
    let mut correct = 0;
    for (i, r) in matched.iter().enumerate() {
        check_step(control, i)?;
        let predicted = r.predicted.as_deref().unwrap_or(&abstained);
        if !columns.iter().any(|v| v == predicted) {
            columns.push(predicted.to_owned());
        }
        if let Some(label) = &r.predicted {
            decided += 1;
            correct += usize::from(label == &r.actual);
        }
        *truth.entry(r.actual.as_str()).or_insert(0usize) += 1;
        *predictions.entry(predicted).or_insert(0usize) += 1;
        cells
            .entry((&r.actual, predicted))
            .or_default()
            .extend(r.links());
    }
    let n = matched.len();
    let mut class_f1 = Vec::new();
    for label in labels {
        let actual = label.as_str();
        let support = truth.get(actual).copied().unwrap_or_default();
        for target in &columns {
            let predicted = target.as_str();
            let rows = cells.remove(&(actual, predicted)).unwrap_or_default();
            let count = rows.len() / 2;
            let pred = predictions.get(predicted).copied().unwrap_or_default();
            let (precision, recall, f1) = if actual == predicted {
                let f1 = ratio(2 * count, support + pred);
                class_f1.extend(f1);
                (ratio(count, pred), ratio(count, support), f1)
            } else {
                (None, None, None)
            };
            out.push(json!({"actual":actual,"predicted":predicted,"count":count,"support":support,
                "predicted_count":pred,"row_share":ratio(count,support),"precision":precision,"recall":recall,"f1":f1,
                "coverage":ratio(decided,n),"accuracy":ratio(correct,n),"accuracy_decided":ratio(correct,decided),
                "evaluated":n}),rows)?;
        }
    }
    out.audit["withheld"] = json!(n - decided);
    out.audit["retained_classes"] = json!(class_f1.len());
    out.audit["macro_f1"] =
        json!((!class_f1.is_empty()).then(|| class_f1.iter().sum::<f64>() / class_f1.len() as f64));
    out.audit["accuracy"] = json!(ratio(correct, n));
    out.audit["coverage"] = json!(ratio(decided, n));
    Ok(())
}
fn sweep(
    out: &mut Frame,
    mut pairs: Vec<Pair>,
    positive: &str,
    control: &RunControl,
) -> Result<()> {
    let positives = pairs.iter().filter(|r| r.actual == positive).count();
    let negatives = pairs.len() - positives;
    ensure!(
        positives > 0 && negatives > 0,
        "正类 {positives} 个、其余 {negatives} 个。只有一类真值，不能计算 ROC 或 PR。"
    );
    pairs.sort_by(|a, b| b.score.total_cmp(&a.score));
    control.check()?;
    let (mut tp, mut fp, mut i, mut start) = (0usize, 0usize, 0usize, 0usize);
    let (mut last_fpr, mut last_tpr, mut auc, mut ap) = (0.0, 0.0, 0.0, 0.0);
    loop {
        let fpr = fp as f64 / negatives as f64;
        let recall = tp as f64 / positives as f64;
        let precision = ratio(tp, i);
        auc += (fpr - last_fpr) * (recall + last_tpr) * 0.5;
        ap += (recall - last_tpr) * precision.unwrap_or(0.);
        let threshold = i.checked_sub(1).map(|j| pairs[j].score);
        out.push(json!({"positive_label":positive,"threshold":threshold,"tp":tp,"fp":fp,"tn":negatives-fp,
            "fn":positives-tp,"fpr":fpr,"tpr":recall,"precision":precision,"recall":recall,"added":i-start,
            "positives":positives,"negatives":negatives}),pairs[start..i].iter().flat_map(Pair::links).collect())?;
        if i == pairs.len() {
            break;
        }
        last_fpr = fpr;
        last_tpr = recall;
        start = i;
        let score = pairs[i].score;
        while i < pairs.len() && pairs[i].score == score {
            check_step(control, i)?;
            if pairs[i].actual == positive {
                tp += 1
            } else {
                fp += 1
            }
            i += 1;
        }
    }
    for r in &mut out.rows {
        r["roc_auc"] = json!(auc);
        r["average_precision"] = json!(ap);
    }
    out.audit["roc_auc"] = json!(auc);
    out.audit["average_precision"] = json!(ap);
    out.audit["tie_policy"] = "同分同时进入。每步来源仅列新进入的对象，计数为累计值。".into();
    out.audit["score_scope"] = "全部匹配对象的模型原分。阈值和人工核定不改变排序。".into();
    Ok(())
}
