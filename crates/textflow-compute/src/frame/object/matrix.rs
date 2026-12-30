//! Typed document, term and embedding matrices. The in-memory handle is
//! shared by sibling nodes. Its persisted scalar table contains every used
//! coordinate (named sparse entries or a dense JSON array) and stable keys.
pub(super) mod affiliations;
mod neighbors;
mod restarts;
pub(super) mod study;
use super::Operation;
use crate::{
    AnalysisTuning, RunControl,
    features::spherical::{CenterRule, Row, Vectors},
    frame::{Frame, MAX_CELLS, Origin, check_step, list, names, number, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(serde::Serialize, serde::Deserialize)]
pub(in crate::frame) struct Data {
    vectors: Vectors,
    unit: String,
    space: String,
    features: Vec<String>,
}
impl Data {
    // Only an internal checkpoint may restore a matrix. A user-supplied
    // scalar table never obtains a typed handle by using these column names.
    pub(in crate::frame) fn restore(
        &mut self,
        rows: &[Value],
        audit: &Value,
        control: &RunControl,
    ) -> Result<()> {
        let width = self.vectors.width;
        ensure!(
            (1..=MAX_COMPONENTS).contains(&width)
                && self.features.len() == width
                && self.vectors.rows.len() == rows.len()
                && audit["space_id"] == self.space,
            "矩阵检查点维度不符"
        );
        for (i, (raw, row)) in rows.iter().zip(&self.vectors.rows).enumerate() {
            check_step(control, i)?;
            ensure!(
                raw["space_id"] == self.space
                    && raw["dimensions"] == width
                    && raw["nonzero"] == row.len()
                    && row
                        .iter()
                        .all(|(k, x)| *k < width && x.is_finite() && x.abs() <= 1.000000001)
                    && row.windows(2).all(|pair| pair[0].0 < pair[1].0),
                "矩阵检查点含无效向量"
            );
        }
        self.vectors.control = control.clone();
        Ok(())
    }
}
impl std::fmt::Debug for Data {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Matrix")
            .field("rows", &self.vectors.rows.len())
            .field("columns", &self.vectors.width)
            .field("space", &self.space)
            .finish()
    }
}
pub(super) const MATRIX: &[&str] = &[
    "object_id",
    "unit",
    "dimensions",
    "nonzero",
    "input_norm",
    "weighting",
    "space_id",
    "format",
    "vector",
    "exclusion",
];
pub(super) const MEMBERS: &[&str] = &[
    "object_id",
    "group_id",
    "group_size",
    "distance_to_centroid",
    "medoid_id",
    "distance_to_medoid",
    "unit",
    "space_id",
    "exclusion",
];
pub(super) const METRICS: &[&str] = &[
    "row_type",
    "cluster_id",
    "cluster_count",
    "cluster_size",
    "cluster_share",
    "sample_count",
    "silhouette_score",
    "davies_bouldin_score",
    "sampled_clusters",
    "evaluation_space",
    "evaluation_dimensions",
    "evaluation_distance",
    "weakest_doc_id",
    "weakest_silhouette",
    "nearest_cluster_id",
    "within_cluster_spread",
    "db_component",
    "evaluation_note",
    "space_id",
];
const MAX_COMPONENTS: usize = 100_000;
fn integer(c: &Value, k: &str, min: usize, max: usize, label: &str) -> Result<usize> {
    c[k].as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .filter(|v| (min..=max).contains(v))
        .with_context(|| format!("「{label}」须为 {min} 到 {max} 之间的整数"))
}
pub(super) fn check(kind: &str, c: &Value, t: &Frame) -> Result<()> {
    let f = |key: &str| text(c, key);
    if matches!(kind, "term_matrix" | "vector_matrix") && !f("order_field").is_empty() {
        t.require(f("order_field"))?;
    }
    match kind {
        "term_matrix" => {
            for key in ["id_field", "term_field", "count_field"] {
                t.require(f(key))?;
            }
            ensure!(
                [f("id_field"), f("term_field"), f("count_field")]
                    .into_iter()
                    .collect::<HashSet<_>>()
                    .len()
                    == 3,
                "编号、词项和次数需要三个不同的字段"
            );
            ensure!(
                matches!(f("axis"), "document" | "term"),
                "请选择按文档或词项建矩阵"
            );
            ensure!(
                matches!(f("weighting"), "tfidf" | "binary" | "sqrt" | "tf"),
                "请选择权重口径"
            );
        }
        "vector_matrix" => {
            t.require(f("id_field"))?;
            ensure!(
                matches!(
                    f("unit"),
                    "document" | "paragraph" | "sentence" | "term" | "vertex" | "record"
                ),
                "请明确一行向量代表的对象"
            );
            match f("vector_format") {
                "vector" => t.require(f("vector_field"))?,
                "wide" => {
                    let cols = list(c, "features");
                    ensure!(
                        !cols.is_empty() && !cols.iter().any(|s| s == f("id_field")),
                        "请填写不含编号的特征列名，按模型使用顺序排列"
                    );
                    names(t, &cols)?;
                }
                _ => bail!("请选择向量列或多列特征"),
            }
        }
        "matrix_neighbors" => neighbors::check(c)?,
        "matrix_stability" => restarts::check(c)?,
        "matrix_clusters" => {
            center_rule(c)?;
            integer(c, "groups", 1, 32, "期望组数")?;
            integer(c, "document_iterations", 1, 1000, "迭代上限")?;
            if f("start_mode") == "seed" {
                integer(c, "seed", 0, u32::MAX as usize, "随机种子")?;
            } else {
                ensure!(f("start_mode") == "richest", "请选择初始化方式");
            }
        }
        "map_members" => {
            t.require(f("id_field"))?;
            t.require(f("group_field"))?;
            ensure!(f("id_field") != f("group_field"), "成员编号和分组列应不同");
            ensure!(
                matches!(
                    f("unit"),
                    "document" | "paragraph" | "sentence" | "term" | "vertex" | "record"
                ),
                "请明确一条成员记录代表的对象"
            );
        }
        "matrix_evaluation" => {
            ensure!(
                matches!(f("alignment"), "same" | "compare"),
                "请选择空间对齐方式"
            );
            integer(c, "silhouette_samples", 0, 100_000, "轮廓抽样数")?;
            ensure!(
                matches!(
                    f("evaluation_distance"),
                    "cosine" | "euclidean" | "manhattan"
                ),
                "请选择距离"
            );
        }
        _ => {}
    }
    Ok(())
}

fn id(v: &Value) -> Result<String> {
    let s = match v {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(x) if x.is_i64() || x.is_u64() => x.to_string(),
        _ => bail!("对象编号必须是非空文本或整数"),
    };
    ensure!(
        !s.is_empty() && s.len() <= 1024,
        "对象编号为空或超过 1024 字节"
    );
    Ok(s)
}
fn metadata_index(c: &Value, meta: &Frame, control: &RunControl) -> Result<HashMap<String, usize>> {
    let mut metadata = HashMap::with_capacity(meta.rows.len());
    for (i, row) in meta.rows.iter().enumerate() {
        check_step(control, i)?;
        let key =
            id(&row[text(c, "id_field")]).with_context(|| format!("元数据第 {} 行", i + 1))?;
        if let Some(previous) = metadata.insert(key, i) {
            bail!(
                "元数据编号重复，见第 {} 行和第 {} 行。请先按文档汇总或去重。",
                previous + 1,
                i + 1
            );
        }
    }
    Ok(metadata)
}
fn bounded(v: f64) -> bool {
    v.is_finite() && v.abs() <= 1e100 && (v == 0. || v.abs() >= 1e-100)
}
fn norm(row: &Row) -> f64 {
    row.iter().map(|x| x.1 * x.1).sum::<f64>().sqrt()
}

struct Source {
    rows: Vec<Row>,
    keys: Vec<String>,
    origins: Vec<Vec<Origin>>,
    features: Vec<String>,
    unit: String,
    method: String,
    dense: bool,
    model: String,
}
impl Source {
    // The default is independent of import order. For comparisons against a
    // seeded run, authors can supply a stable position for each object. This
    // also keeps the corresponding source rows together after reordering.
    fn reorder(&mut self, t: &Frame, key: &str, control: &RunControl) -> Result<()> {
        if key.is_empty() {
            return Ok(());
        }
        let mut indexed = BTreeMap::new();
        for (i, ((obj, row), origins)) in self
            .keys
            .drain(..)
            .zip(self.rows.drain(..))
            .zip(self.origins.drain(..))
            .enumerate()
        {
            check_step(control, i)?;
            let mut position = None;
            for &Origin(_, idx) in &origins {
                let value = &t.rows[idx][key];
                let p = value
                    .as_u64()
                    .or_else(|| value.as_str()?.trim().parse::<u64>().ok())
                    .filter(|v| *v > 0)
                    .with_context(|| format!("第 {} 行的顺序列「{key}」必须是正整数", idx + 1))?;
                ensure!(
                    position.replace(p).is_none_or(|old| old == p),
                    "同一个对象「{obj}」出现不同次序，请核对每个编号的顺序列"
                );
            }
            let p = position.context("矩阵行缺少原始记录")?;
            ensure!(
                indexed.insert(p, (obj, row, origins)).is_none(),
                "顺序列「{key}」的第 {p} 位属于多个对象，请先保证次序唯一"
            );
        }
        for (obj, row, origins) in indexed.into_values() {
            self.keys.push(obj);
            self.rows.push(row);
            self.origins.push(origins);
        }
        Ok(())
    }
    fn build(
        mut self,
        op: &Operation,
        c: &Value,
        t: &Frame,
        control: &RunControl,
    ) -> Result<Frame> {
        let order = text(c, "order_field");
        self.reorder(t, order, control)?;
        let dims = self.features.len();
        ensure!(
            dims > 0 && dims <= MAX_COMPONENTS,
            "矩阵需要 1 到 {MAX_COMPONENTS} 个维度"
        );
        let norms = self.rows.iter().map(norm).collect::<Vec<_>>();
        let mut vectors = Vectors {
            control: control.clone(),
            rows: self.rows,
            width: dims,
        };
        vectors.normalize();
        let mut digest = Sha256::new();
        digest.update(serde_json::to_vec(&(
            &self.unit,
            &self.method,
            &self.model,
            &self.features,
        ))?);
        for (i, (key, r)) in self.keys.iter().zip(&vectors.rows).enumerate() {
            check_step(control, i)?;
            digest.update(serde_json::to_vec(&(key, r))?);
        }
        let mut space = String::with_capacity(64);
        for byte in digest.finalize() {
            use std::fmt::Write;
            write!(space, "{byte:02x}")?;
        }
        let mut out = Frame::new(op.labels(), vec![])?;
        let mut zero = 0;
        let mut nnz = 0;
        for (i, ((key, row), origins)) in self
            .keys
            .iter()
            .zip(&vectors.rows)
            .zip(self.origins.drain(..))
            .enumerate()
        {
            check_step(control, i)?;
            let payload = if self.dense {
                let mut wide = vec![0.; dims];
                for &(j, v) in row {
                    wide[j] = v;
                }
                serde_json::to_string(&wide)?
            } else {
                let named = row
                    .iter()
                    .map(|&(j, v)| (&self.features[j], v))
                    .collect::<Vec<_>>();
                serde_json::to_string(&named)?
            };
            nnz += row.len();
            zero += usize::from(row.is_empty());
            out.push(json!({"object_id":key,"unit":self.unit,"dimensions":dims,"nonzero":row.len(),"input_norm":norms[i],
                "weighting":self.method,"space_id":space,"format":if self.dense{"dense"}else{"named_sparse"},
                "vector":payload,"exclusion":if row.is_empty(){Some("零向量")}else{None}}),origins)?;
        }
        out.audit = json!({"unit":self.unit,"order_field":if order.is_empty(){"object_id"}else{order},"weighting":self.method,"model":self.model,"dimensions":dims,"nonzero":nnz,
            "normalization":"l2","space_id":space,"zero_rows":zero,"feature_preview":&self.features[..dims.min(64)],
            "exclusions":{"zero_vector":zero},"excluded_count":zero,"eligible":out.rows.len()-zero});
        out.matrix = Some(Box::new(Data {
            vectors,
            unit: self.unit,
            space,
            features: self.features,
        }));
        Ok(out)
    }
}

fn terms(c: &Value, t: &Frame, control: &RunControl) -> Result<Source> {
    let (doc, term, count) = (
        text(c, "id_field"),
        text(c, "term_field"),
        text(c, "count_field"),
    );
    let transposed = c["axis"] == "term";
    let method = text(c, "weighting");
    let mut records = BTreeMap::<String, BTreeMap<String, f64>>::new();
    let mut vocabulary = BTreeSet::new();
    let mut origins = BTreeMap::<String, Vec<Origin>>::new();
    for (i, r) in t.rows.iter().enumerate() {
        check_step(control, i)?;
        let d = id(&r[doc]).with_context(|| format!("第 {} 行的文档编号不可用", i + 1))?;
        let word = id(&r[term]).with_context(|| format!("第 {} 行的词项不可用", i + 1))?;
        let tf = number(&r[count])
            .filter(|n| *n >= 0. && n.fract() == 0. && *n <= 1e12)
            .with_context(|| format!("第 {} 行需要非负整数次数", i + 1))?;
        origins
            .entry(if transposed { word.clone() } else { d.clone() })
            .or_default()
            .push(Origin(0, i));
        vocabulary.insert(word.clone());
        *records.entry(d).or_default().entry(word).or_default() += tf;
    }
    let docs = records.len();
    let keys = records.keys().cloned().collect::<Vec<_>>();
    let words = vocabulary.into_iter().collect::<Vec<_>>();
    let index: HashMap<_, _> = words.iter().enumerate().map(|(i, w)| (w, i)).collect();
    let mut df = vec![0; words.len()];
    for terms in records.values() {
        for (k, &v) in terms {
            if v > 0. {
                df[index[k]] += 1;
            }
        }
    }
    let idf = df
        .iter()
        .map(|n| ((1. + docs as f64) / (1. + *n as f64)).ln() + 1.)
        .collect::<Vec<_>>();
    let mut rows = vec![Row::new(); if transposed { words.len() } else { keys.len() }];
    for (i, terms) in records.values().enumerate() {
        check_step(control, i)?;
        let mut row = terms
            .iter()
            .filter(|(_, v)| **v > 0.)
            .map(|(w, &v)| {
                let j = index[w];
                (j, if method == "tf" { v } else { v * idf[j] })
            })
            .collect::<Row>();
        // Original document matrix normalizes TF-IDF before the weight
        // transformation and optional transpose, then normalizes each axis.
        if method != "tf" && !row.is_empty() {
            let n = norm(&row);
            for (_, v) in &mut row {
                *v = match method {
                    "sqrt" => (*v / n).sqrt(),
                    "binary" => 1.,
                    _ => *v / n,
                };
            }
        }
        if transposed {
            for (j, v) in row {
                rows[j].push((i, v));
            }
        } else {
            rows[i] = row;
        }
    }
    let (keys, features) = if transposed {
        (words, keys)
    } else {
        (keys, words)
    };
    Ok(Source {
        rows,
        keys,
        features,
        origins: origins.into_values().collect(),
        unit: text(c, "axis").into(),
        method: method.into(),
        dense: false,
        model: String::new(),
    })
}

fn dense(c: &Value, t: &Frame, control: &RunControl) -> Result<Source> {
    let (obj, field) = (text(c, "id_field"), text(c, "vector_field"));
    let wide = c["vector_format"] == "wide";
    let mut features = if wide { list(c, "features") } else { vec![] };
    let mut records = BTreeMap::new();
    let mut model = text(c, "model_name").to_owned();
    let unit = text(c, "unit");
    for (i, r) in t.rows.iter().enumerate() {
        check_step(control, i)?;
        let key = id(&r[obj]).with_context(|| format!("第 {} 行编号无效", i + 1))?;
        if !wide {
            if let Some(name) = r["model"].as_str() {
                if model.is_empty() {
                    model = name.into();
                }
                ensure!(
                    model == name,
                    "第 {} 行模型与其他向量不同。即使维数相同，也请分开分析。",
                    i + 1
                );
            }
            if let Some(raw) = r["unit"].as_str() {
                ensure!(
                    unit == raw,
                    "第 {} 行记录单位是 {raw}。请核对对象单位和编号列。",
                    i + 1
                );
            }
        }
        let values = if wide {
            features
                .iter()
                .map(|k| number(&r[k]).with_context(|| format!("第 {} 行的「{k}」不是数值", i + 1)))
                .collect::<Result<Vec<_>>>()?
        } else {
            match &r[field] {
                Value::String(s) => {
                    ensure!(s.len() <= 4 << 20, "单条向量超过 4 MiB");
                    serde_json::from_str::<Vec<f64>>(s)
                        .with_context(|| format!("第 {} 行应为 JSON 数值数组", i + 1))?
                }
                Value::Array(a) => a
                    .iter()
                    .map(|v| v.as_f64().context("向量含非数值元素"))
                    .collect::<Result<_>>()?,
                _ => bail!("第 {} 行缺少向量。请在向量节点启用导出向量值。", i + 1),
            }
        };
        ensure!(
            !values.is_empty()
                && values.len() <= MAX_COMPONENTS
                && (i + 1).saturating_mul(values.len()) <= MAX_CELLS,
            "向量表最多 400 万个分量，单个向量需要 1 至 {MAX_COMPONENTS} 维"
        );
        if features.is_empty() {
            features = (1..=values.len()).map(|n| n.to_string()).collect();
        }
        ensure!(
            features.len() == values.len()
                && (wide
                    || r["dimensions"]
                        .as_u64()
                        .is_none_or(|n| n as usize == values.len())),
            "对象「{key}」的维度不匹配"
        );
        ensure!(
            values.iter().copied().all(bounded),
            "对象「{key}」的向量存在非有限数或极端量级，请核对缩放"
        );
        let row = values
            .into_iter()
            .enumerate()
            .filter(|(_, x)| *x != 0.)
            .collect::<Row>();
        ensure!(
            records
                .insert(key.clone(), (row, vec![Origin(0, i)]))
                .is_none(),
            "对象「{key}」有重复向量。按段或按句时请选择独立的单元编号。"
        );
    }
    let mut rows = Vec::new();
    let mut keys = Vec::new();
    let mut origins = Vec::new();
    for (key, (row, where_from)) in records {
        keys.push(key);
        rows.push(row);
        origins.push(where_from);
    }
    Ok(Source {
        rows,
        keys,
        origins,
        features,
        unit: unit.into(),
        method: if wide { "wide" } else { "embedding" }.into(),
        model,
        dense: true,
    })
}

fn handle(t: &Frame) -> Result<&Data> {
    let data = t
        .matrix
        .as_deref()
        .context("请连接由词项或数值向量构建的矩阵。历史表需要重新映射。")?;
    ensure!(
        t.rows.len() == data.vectors.rows.len() && t.audit["space_id"] == data.space,
        "矩阵编号与内容已不匹配"
    );
    Ok(data)
}

fn center_rule(c: &Value) -> Result<CenterRule> {
    match c.get("cluster_method") {
        None => Ok(CenterRule::Mean),
        Some(v) => v
            .as_str()
            .and_then(CenterRule::named)
            .context("请选择球面 K 均值或余弦 K 中心点"),
    }
}

fn fit(op: &Operation, c: &Value, t: &Frame, control: &RunControl) -> Result<Frame> {
    let data = handle(t)?;
    let g = c["groups"].as_u64().unwrap() as usize;
    let iterations = c["document_iterations"].as_u64().unwrap() as usize;
    let matrix = &data.vectors;
    let seeded = c["start_mode"] == "seed";
    let rule = center_rule(c)?;
    let seed = seeded.then(|| c["seed"].as_u64().unwrap() as u32);
    let partition = matrix.partition(g, iterations, seed, rule);
    control.check()?;
    let info = partition.info;
    let mut size = vec![0usize; info.groups];
    for &label in partition.labels.iter().flatten() {
        size[label] += 1;
    }
    let mut out = Frame::new(op.labels(), vec![])?;
    for (i, item) in t.rows.iter().enumerate() {
        check_step(control, i)?;
        let cluster = partition.labels[i];
        let medoid = cluster
            .and_then(|j| partition.medoids.get(j))
            .map(|&rep| &t.rows[rep]["object_id"]);
        let distance = cluster.map(|_| 1. - partition.cosine[i]);
        out.push(json!({"object_id":item["object_id"],"group_id":cluster.map(|j|j+1),"group_size":cluster.map(|j|size[j]),
            "distance_to_centroid":distance.filter(|_|medoid.is_none()),
            "medoid_id":medoid,"distance_to_medoid":distance.filter(|_|medoid.is_some()),"unit":data.unit,
            "space_id":data.space,"exclusion":item["exclusion"]}),vec![Origin(0,i)])?;
    }
    out.audit = json!({"algorithm":info.method,"unit":data.unit,"space_id":data.space,
        "dimensions":matrix.width,"requested_k":g,"actual_k":size.len(),"iterations":info.iterations,"converged":info.converged,
        "first_object":partition.initial.map(|i|&t.rows[i]["object_id"]),"order_field":t.audit["order_field"],
        "start_mode":c["start_mode"],"seed":seed,"iteration_limit":iterations,"weighting":t.audit["weighting"],
        "excluded_count":info.zero_rows,"exclusions":{"zero_vector":info.zero_rows},"eligible":t.rows.len()-info.zero_rows});
    Ok(out)
}
fn projection(op: &Operation, t: &Frame, control: &RunControl) -> Result<Frame> {
    let data = handle(t)?;
    let n = data.vectors.rows.iter().filter(|r| !r.is_empty()).count();
    ensure!(n >= 2, "二维投影至少需要两个非零向量");
    let coords = data.vectors.coordinates();
    let mut out = Frame::new(op.labels(), vec![])?;
    for (i, (x, y)) in coords.into_iter().enumerate() {
        check_step(control, i)?;
        let good = !data.vectors.rows[i].is_empty();
        let r = &t.rows[i];
        out.push(
            json!({"object_id":r["object_id"],"x":good.then_some(x),"y":good.then_some(y),
            "unit":data.unit,"space_id":data.space,"exclusion":r["exclusion"]}),
            vec![Origin(0, i)],
        )?;
    }
    out.audit = json!({"algorithm":"centered_pca","input_dimensions":data.features.len(),"unit":data.unit,
        "space_id":data.space,"eligible":n,"excluded_count":t.rows.len()-n,"exclusions":{"zero_vector":t.rows.len()-n},
        "interpretation":"二维坐标仅用于观察，不代替原始向量评价。"});
    Ok(out)
}
fn imported(op: &Operation, c: &Value, t: &Frame, control: &RunControl) -> Result<Frame> {
    let (key, label, unit) = (text(c, "id_field"), text(c, "group_field"), text(c, "unit"));
    let mut ids = HashSet::new();
    let mut groups = BTreeMap::<String, usize>::new();
    let mut out = Frame::new(op.labels(), vec![])?;
    let mut skipped = 0;
    for (i, r) in t.rows.iter().enumerate() {
        check_step(control, i)?;
        let obj = id(&r[key]).with_context(|| format!("第 {} 行编号无效", i + 1))?;
        ensure!(
            ids.insert(obj.clone()),
            "对象「{obj}」对应多行成员记录，请明确唯一归属"
        );
        let tag = if super::super::missing(&r[label]) {
            ensure!(
                c["missing_group"] == "exclude",
                "第 {} 行缺少组号。请补全或明确排除。",
                i + 1
            );
            skipped += 1;
            None
        } else {
            let tag = id(&r[label]).with_context(|| format!("第 {} 行组号无效", i + 1))?;
            *groups.entry(tag.clone()).or_default() += 1;
            Some(tag)
        };
        out.push(
            json!({"object_id":obj,"group_id":tag,"group_size":null,"unit":unit,"space_id":null,
            "distance_to_centroid":null,"medoid_id":null,"distance_to_medoid":null,"exclusion":if tag.is_none(){Some("缺少组号")}else{None}}),
            vec![Origin(0, i)],
        )?;
    }
    for r in &mut out.rows {
        if let Some(tag) = r["group_id"].as_str() {
            r["group_size"] = json!(groups[tag]);
        }
    }
    out.audit = json!({"unit":unit,"algorithm":"provided","actual_k":groups.len(),"exclusions":{"missing_group":skipped},"excluded_count":skipped});
    Ok(out)
}
fn summary(op: &Operation, t: &Frame, control: &RunControl) -> Result<Frame> {
    let mut groups = BTreeMap::<String, Vec<usize>>::new();
    let mut n = 0;
    for (i, r) in t.rows.iter().enumerate() {
        check_step(control, i)?;
        if !r["group_id"].is_null() {
            groups.entry(id(&r["group_id"])?).or_default().push(i);
            n += 1;
        }
    }
    let mut out = Frame::new(op.labels(), vec![])?;
    for (g, indices) in groups {
        let medoid = &t.rows[indices[0]]["medoid_id"];
        let measure = if medoid.is_null() {
            "distance_to_centroid"
        } else {
            "distance_to_medoid"
        };
        let distances = indices
            .iter()
            .filter_map(|&i| Some((i, t.rows[i][measure].as_f64()?)))
            .collect::<Vec<_>>();
        let closest = if medoid.is_null() {
            distances
                .iter()
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|&(i, _)| &t.rows[i]["object_id"])
        } else {
            Some(medoid)
        };
        let mean = (!distances.is_empty())
            .then(|| distances.iter().map(|x| x.1).sum::<f64>() / distances.len() as f64);
        out.push(
            json!({"group_id":g,"group_size":indices.len(),"share":indices.len() as f64/n as f64,
            "assigned":n,"total":t.rows.len(),"closest_object":closest,"mean_distance":mean,"distance_basis":mean.map(|_|measure)}),
            indices.into_iter().map(|i| Origin(0, i)).collect(),
        )?;
    }
    out.audit = json!({"unit":t.audit["unit"],"eligible":n,"excluded_count":t.rows.len()-n,"denominator":"assigned"});
    Ok(out)
}
/// One-to-one key alignment, even if a file is reordered. Never intersect
/// silently: the user must first select the intended population explicitly.
fn align(left: &Frame, right: &Frame) -> Result<Vec<usize>> {
    ensure!(
        left.audit["unit"] == right.audit["unit"],
        "两边对象单位不同。请先统一到同一文档、词项或单元范围。"
    );
    ensure!(
        left.rows.len() == right.rows.len(),
        "两边对象数不同（{} 与 {}）。请先按编号回选同一批对象。",
        left.rows.len(),
        right.rows.len()
    );
    let mut index = HashMap::new();
    for (i, r) in right.rows.iter().enumerate() {
        ensure!(
            index.insert(id(&r["object_id"])?, i).is_none(),
            "成员表编号重复"
        );
    }
    left.rows
        .iter()
        .map(|r| {
            let obj = id(&r["object_id"])?;
            index
                .remove(&obj)
                .with_context(|| format!("右表缺少唯一的对象「{obj}」，请检查对象单位和编号。"))
        })
        .collect()
}

fn numbered(index: &mut BTreeMap<String, usize>, tag: &Value) -> Result<usize> {
    let n = index.len();
    Ok(*index.entry(id(tag)?).or_insert(n))
}
fn compare(op: &Operation, a: &Frame, b: &Frame, control: &RunControl) -> Result<Frame> {
    let order = align(a, b)?;
    let mut x = Vec::new();
    let mut y = Vec::new();
    let mut left = BTreeMap::new();
    let mut right = BTreeMap::new();
    let mut origins = Vec::new();
    let mut excluded = 0usize;
    for (i, j) in order.into_iter().enumerate() {
        check_step(control, i)?;
        let p = &a.rows[i]["group_id"];
        let q = &b.rows[j]["group_id"];
        ensure!(
            p.is_null() == q.is_null(),
            "编号 {} 的排除口径不同，请先统一评估样本。",
            a.rows[i]["object_id"]
        );
        if p.is_null() {
            excluded += 1;
            continue;
        }
        x.push(numbered(&mut left, p)?);
        y.push(numbered(&mut right, q)?);
        origins.extend([Origin(0, i), Origin(1, j)]);
    }
    ensure!(
        (2..x.len()).contains(&left.len()) && (2..y.len()).contains(&right.len()),
        "两边都需至少两组且不能每个对象单独成组，才能解释调整兰德指数"
    );
    let mut out = Frame::new(op.labels(), vec![])?;
    let ari = crate::stability::adjusted_rand(&x, &y);
    out.push(json!({"objects":x.len(),"left_groups":left.len(),"right_groups":right.len(),"adjusted_rand":ari,"excluded":excluded}),origins)?;
    out.audit = json!({"metric":"adjusted_rand","unit":a.audit["unit"],"excluded_count":excluded,"eligible":x.len()});
    Ok(out)
}
fn evaluate(
    op: &Operation,
    c: &Value,
    a: &Frame,
    b: &Frame,
    control: &RunControl,
) -> Result<Frame> {
    let data = handle(a)?;
    let order = align(a, b)?;
    let matched = b.audit["space_id"] == data.space;
    ensure!(
        matched || c["alignment"] == "compare",
        "成员记录来自其他空间或外部标签。要在本矩阵上评价这份固定分组，请选择“按相同编号跨空间评价”。"
    );
    let mut groups = BTreeMap::new();
    let mut labels = Vec::new();
    let mut ids = Vec::new();
    let mut indices = Vec::new();
    let mut zero = 0;
    let mut missing = 0;
    let mut reordered = 0;
    for (i, &j) in order.iter().enumerate() {
        check_step(control, i)?;
        if i != j {
            reordered += 1;
        }
        if data.vectors.rows[i].is_empty() {
            zero += 1;
            continue;
        }
        let group = &b.rows[j]["group_id"];
        if group.is_null() {
            missing += 1;
            continue;
        }
        labels.push(numbered(&mut groups, group)?);
        ids.push(text(&a.rows[i], "object_id"));
        indices.push(i);
    }
    let n = indices.len();
    ensure!(
        (2..=32).contains(&groups.len()) && n > groups.len(),
        "有效对象 {n} 个，实际 {} 组。评价至少要有两个组、最多 32 组，且组数小于有效对象数。",
        groups.len()
    );
    let mut names = vec![String::new(); groups.len()];
    for (name, i) in groups {
        names[i] = name;
    }
    let cfg = AnalysisTuning {
        evaluation_distance: serde_json::from_value(c["evaluation_distance"].clone())?,
        silhouette_samples: c["silhouette_samples"].as_u64().unwrap() as usize,
        cluster_breakdown: c["cluster_breakdown"] != false,
        ..Default::default()
    };
    let samples = if cfg.silhouette_samples == 0 {
        n
    } else {
        n.min(cfg.silhouette_samples)
    };
    let work = data
        .vectors
        .rows
        .iter()
        .map(Vec::len)
        .sum::<usize>()
        .saturating_mul(samples);
    ensure!(
        work <= 400_000_000,
        "轮廓系数预计要比较约 {work} 个分量，请将抽样数或对象范围调小。"
    );
    let metrics =
        crate::evaluation::evaluate_membership(&data.vectors, &indices, &ids, &labels, &cfg)?;
    let mut out = Frame::new(op.labels(), vec![])?;
    for mut row in metrics {
        let group = row["cluster_id"].as_u64().map(|n| n as usize);
        let mut origins = Vec::new();
        for (&i, &label) in indices.iter().zip(&labels) {
            if group.is_none_or(|g| g == label) {
                origins.extend([Origin(0, i), Origin(1, order[i])]);
            }
        }
        for key in ["cluster_id", "nearest_cluster_id"] {
            if let Some(i) = row[key].as_u64() {
                row[key] = json!(names[i as usize]);
            }
        }
        row["space_id"] = json!(data.space);
        row["evaluation_space"] = json!(a.audit["weighting"]);
        row["evaluation_dimensions"] = json!(data.features.len());
        row["evaluation_distance"] = json!(cfg.evaluation_distance);
        if let Some(v) = row.as_object_mut() {
            v.retain(|k, _| op.columns.contains(&k.as_str()));
        }
        out.push(row, origins)?;
    }
    out.audit = json!({"unit":data.unit,"space_id":data.space,"matched_space":matched,
        "dimensions":data.features.len(),"recorded_group_space":b.audit["space_id"],"realigned":reordered,
        "eligible":n,"excluded_count":missing+zero,"exclusions":{"zero_vector":zero,"missing_group":missing},"sample_count":samples});
    Ok(out)
}

pub(super) fn run(
    op: &Operation,
    c: &Value,
    a: &Frame,
    b: Option<&Frame>,
    control: &RunControl,
) -> Result<Frame> {
    let rhs = || b.context("需要另一份成员表");
    match op.kind {
        "term_matrix" => terms(c, a, control)?.build(op, c, a, control),
        "vector_matrix" => dense(c, a, control)?.build(op, c, a, control),
        "matrix_clusters" => fit(op, c, a, control),
        "matrix_neighbors" => neighbors::run(op, c, a, control),
        "matrix_stability" => restarts::run(op, c, a, rhs()?, control),
        "matrix_projection" => projection(op, a, control),
        "map_members" => imported(op, c, a, control),
        "group_institutions" => {
            affiliations::run(op, c, a, b.context("请连接文档字段表")?, control)
        }
        "group_summary" => summary(op, a, control),
        "compare_members" => compare(op, a, rhs()?, control),
        "matrix_evaluation" => evaluate(op, c, a, rhs()?, control),
        "matrix_study" => study::run(c, a, b.context("缺少元数据表")?, control),
        _ => bail!("未知的矩阵处理方法"),
    }
}

#[cfg(test)]
mod tests;
