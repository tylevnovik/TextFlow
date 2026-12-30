//! Deterministic local-only sampling for the published inference workloads.
use super::{
    corpus::{label, parse},
    read_corpus,
};
use crate::common::{digest, root, save_report};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{self, PathBuf},
};

#[derive(clap::Args)]
pub struct Args {
    /// Local prefiltered JSONL directory.
    #[arg(long)]
    source: PathBuf,
    /// New private directory outside this repository.
    #[arg(long)]
    output: PathBuf,
}

type Samples = Vec<(String, Vec<Value>)>;

fn order(n: usize, dataset: &str) -> Vec<usize> {
    let mut indices = (0..n).collect::<Vec<_>>();
    indices.sort_by_cached_key(|i| digest(format!("textflow-v1/{dataset}/{i}")));
    indices
}

fn text(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .context("missing sentence text")
}

fn chinese(atec: &[Value], lcqmc: &[Value], counts: &[usize]) -> Result<Samples> {
    let mut selections = counts
        .iter()
        .map(|n| (format!("pairs-{}", 2 * n), Vec::new()))
        .collect::<Samples>();
    let mut groups = Vec::new();
    let mut ids = HashMap::new();
    for (name, rows) in [("atec", atec), ("lcqmc", lcqmc)] {
        ensure!(
            counts.iter().all(|&n| rows.len() >= n),
            "not enough sentence pairs"
        );
        let indices = order(rows.len(), name);
        let mut pairs = Vec::new();
        for row in rows {
            let a = text(&row["sentence1"])?;
            let b = text(&row["sentence2"])?;
            let score = label(&row["score"])
                .filter(|&n| n <= 1)
                .context("invalid pair score")?;
            let group = *ids.entry(a).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[group].push(json!({"text":a,"pair":b,"score":score}));
            pairs.push(json!({"sentence1":a,"sentence2":b,"score":score}));
        }
        for (&n, (_, selection)) in counts.iter().zip(&mut selections) {
            selection.extend(indices[..n].iter().map(|&i| pairs[i].clone()));
        }
    }
    let rerank = groups
        .into_iter()
        .filter(|g| g.iter().any(|r| r["score"] != g[0]["score"]))
        .flatten()
        .collect();
    selections.insert(0, ("rerank".into(), rerank));
    Ok(selections)
}

fn bilingual(zh: &[Value], en: &[Value], n: usize) -> Result<Samples> {
    ensure!(
        zh.len() == en.len() && zh.len() >= n,
        "XNLI languages have different lengths or too few rows"
    );
    let mut left = HashMap::new();
    let mut right = HashMap::new();
    let mut pairs = Vec::new();
    let mut zh_rows = Vec::new();
    let mut en_rows = Vec::new();
    for i in order(zh.len(), "xnli") {
        let a = text(&zh[i]["premise"])?;
        let b = text(&en[i]["premise"])?;
        let ah = text(&zh[i]["hypothesis"])?;
        let bh = text(&en[i]["hypothesis"])?;
        let score = label(&zh[i]["label"])
            .filter(|&v| v <= 2)
            .context("invalid XNLI label")?;
        ensure!(label(&en[i]["label"]) == Some(score), "unaligned XNLI rows");
        if left.contains_key(a) || right.contains_key(b) {
            ensure!(
                left.get(a) == Some(&b) && right.get(b) == Some(&a),
                "inconsistent XNLI translations"
            );
        } else {
            left.insert(a, b);
            right.insert(b, a);
            if pairs.len() < n {
                pairs.push(json!({"sentence1":a,"sentence2":b,"score":1}));
            }
        }
        if zh_rows.len() < n {
            zh_rows.push(json!({"text":a,"pair":ah,"label":score}));
            en_rows.push(json!({"text":b,"pair":bh,"label":score}));
        }
    }
    ensure!(pairs.len() == n, "not enough distinct XNLI premises");
    Ok(vec![
        ("xnli-zh".into(), zh_rows),
        ("xnli-en".into(), en_rows),
        ("parallel".into(), pairs),
    ])
}

fn paragraphs(rows: &[Value], count: usize) -> Result<Vec<Value>> {
    let mut sources = Vec::new();
    for row in rows {
        let id = match text(&row["id"]) {
            Ok(id) => id.to_owned(),
            Err(_) => {
                let n = row["id"]
                    .as_f64()
                    .filter(|n| n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.)
                    .context("invalid paragraph ID")?;
                (n as i64).to_string()
            }
        };
        if let Ok(s) = text(&row["text"])
            && (100..=180).contains(&s.chars().count())
        {
            sources.push((digest(id), s));
        }
    }
    ensure!(sources.len() >= count, "not enough paragraphs");
    sources.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(sources
        .into_iter()
        .take(count)
        .map(|(_, s)| json!({"text":s}))
        .collect())
}

pub fn run(args: Args) -> Result<()> {
    let output = path::absolute(&args.output)?;
    let parent = output
        .parent()
        .context("expected a new output directory")?
        .canonicalize()?;
    ensure!(
        !parent.starts_with(root().canonicalize()?),
        "create the local samples outside this repository"
    );
    ensure!(!output.try_exists()?, "output already exists");
    let mut manifest = json!({"sources":{},"samples":{}});
    let mut read = |name: &str| -> Result<Vec<Value>> {
        let bytes = read_corpus(&args.source.join(format!("{name}.jsonl")))?;
        let rows = parse(&bytes)?;
        manifest["sources"][name] = json!({"rows":rows.len(),"sha256":digest(bytes)});
        Ok(rows)
    };
    let mut samples = chinese(&read("atec")?, &read("lcqmc")?, &[128, 1024])?;
    samples.extend(bilingual(&read("xnli-zh")?, &read("xnli-en")?, 512)?);
    samples.push(("t2".into(), paragraphs(&read("t2")?, 64)?));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(false).create(&output)?;
    for (name, rows) in samples {
        let mut data = Vec::new();
        for row in &rows {
            serde_json::to_writer(&mut data, row)?;
            data.push(b'\n');
        }
        if rows.is_empty() {
            data.push(b'\n');
        }
        let mut options = fs::File::options();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .write(true)
            .create_new(true)
            .open(output.join(format!("{name}.jsonl")))?
            .write_all(&data)?;
        manifest["samples"][name] = json!({"rows":rows.len(),"sha256":digest(data)});
    }
    save_report(output.join("manifest.json"), &manifest)?;
    println!("{}", serde_json::to_string_pretty(&manifest)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_pair_labels_and_source_query_order() -> Result<()> {
        let rows = [
            json!({"sentence1":"A","sentence2":"B","score":0.0}),
            json!({"sentence1":"A","sentence2":"D","score":1}),
        ];
        let other = json!({"sentence1":"E","sentence2":"B","score":0});
        let sets = chinese(&rows, &[other.clone(), other], &[2])?;
        assert_eq!(
            sets[0].1,
            [
                json!({"text":"A","pair":"B","score":0}),
                json!({"text":"A","pair":"D","score":1})
            ]
        );
        assert_eq!(sets[1].0, "pairs-4");
        assert_eq!(sets[1].1.len(), 4);
        Ok(())
    }
    #[test]
    fn validates_translations_labels_and_distinct_premises() -> Result<()> {
        let nli = |premise: &str| json!({"premise":premise,"hypothesis":"X","label":2});
        let zh = ["甲", "甲", "乙"].map(nli);
        let mut en = ["A", "A", "B"].map(nli);
        let sets = bilingual(&zh, &en, 2)?;
        let mut pairs = sets[2]
            .1
            .iter()
            .map(|p| {
                format!(
                    "{}{}",
                    p["sentence1"].as_str().unwrap(),
                    p["sentence2"].as_str().unwrap()
                )
            })
            .collect::<Vec<_>>();
        pairs.sort();
        assert_eq!(pairs, ["乙B", "甲A"]);
        assert!(bilingual(&zh, &en, 3).is_err());
        en[0] = nli("C");
        assert!(bilingual(&zh, &en, 2).is_err());
        en[0] = nli("A");
        en[0]["label"] = 1.into();
        assert!(bilingual(&zh, &en, 2).is_err());
        Ok(())
    }
    #[test]
    fn paragraphs_use_unicode_scalars() -> Result<()> {
        let rows = [
            json!({"text":"🚄".repeat(100),"id":1}),
            json!({"text":"🚄".repeat(99),"id":2}),
        ];
        assert_eq!(paragraphs(&rows, 1)?, [json!({"text":"🚄".repeat(100)})]);
        Ok(())
    }
}
