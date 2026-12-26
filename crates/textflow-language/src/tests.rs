use super::*;
use models::{Model, Task};
use std::path::Path;
#[derive(Default)]
struct Fake {
    current: Option<Task>,
    max_chars: Option<usize>,
    inferences: usize,
    active: bool,
}
impl Runtime for Fake {
    fn start(&mut self, spec: &Model, _: &Check<'_>) -> Result<String> {
        self.current = Some(spec.task);
        self.active = true;
        Ok("fixture/1".into())
    }
    fn predict(&mut self, items: &[Input], _: &Check<'_>) -> Result<Vec<Prediction>> {
        self.inferences += items.len();
        Ok(items
            .iter()
            .map(|x| {
                let mut p = Prediction {
                    tokens: x.text.chars().count() + 2,
                    truncated: self.max_chars.is_some_and(|n| {
                        let part = if self.current == Some(Task::Rerank) {
                            x.pair.as_deref().unwrap()
                        } else {
                            &x.text
                        };
                        part.chars().count() > n
                    }),
                    ..Default::default()
                };
                if p.truncated {
                    return p;
                }
                match self.current.unwrap() {
                    Task::Embedding => {
                        let mut v = vec![0.; 512];
                        v[usize::from(x.text.contains('水'))] = 1.;
                        p.values = v;
                    }
                    Task::Sentiment => p.values = vec![-1., 1.],
                    Task::Ner => {
                        if let Some(start) = x.text.find("张三") {
                            p.entities.push(textflow_neural::Entity {
                                start,
                                end: start + "张三".len(),
                                label: "PER".into(),
                                score: 0.9,
                            });
                        }
                    }
                    Task::ZeroShot => {
                        p.values = if x.pair.as_ref().unwrap().contains("环境") {
                            vec![3., 0., -1.]
                        } else {
                            vec![0., 2., 0.]
                        }
                    }
                    Task::Rerank => {
                        p.values = vec![if x.pair.as_ref().unwrap().contains("河流") {
                            2.
                        } else {
                            0.
                        }]
                    }
                    #[allow(unreachable_patterns)]
                    _ => panic!("unexpected task"),
                }
                p
            })
            .collect())
    }
    fn finish(&mut self) {
        self.active = false;
    }
}
fn doc(id: &'static str, text: &'static str) -> Document<'static> {
    Document {
        id,
        title: id,
        text,
        tokens: &[],
        year: Some(2025),
        institution: "",
        kind: "",
        discipline: "",
    }
}
fn test_run(plan: &Plan, docs: &[Document], f: &mut Fake, path: Option<&Path>) -> Result<Output> {
    analyze(
        plan,
        docs,
        f,
        Context {
            cache: path,
            refresh: None,
            tokenize: &|s| vec![s.into()],
            check: &|| Ok(()),
            progress: &mut |_, _| {},
        },
    )
}
fn plan() -> Plan {
    Plan {
        embedding: Some(Default::default()),
        ..Default::default()
    }
}
#[test]
fn fp32_reuse_is_per_input_and_preserves_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("embedding.db");
    let mut f = Fake::default();
    let p = plan();
    let mut rows = [doc("a", "这是水"), doc("b", "测试"), doc("c", "这是水")];
    let one = test_run(&p, &rows, &mut f, Some(&file))?;
    assert_eq!(f.inferences, 2);
    assert!(!f.active);
    let two = test_run(&p, &rows, &mut f, Some(&file))?;
    assert_eq!(one.tables, two.tables);
    assert_eq!(two.details["batches"][0]["cache_hits"], 2);
    rows[1] = doc("b", "第二版");
    let three = test_run(&p, &rows, &mut f, Some(&file))?;
    assert_eq!(three.tables["semantic_embedding"][1]["snippet"], "第二版");
    assert_eq!(f.inferences, 3);
    Ok(())
}
#[test]
fn quantized_cache_requires_the_whole_batch() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("cache.db");
    let mut f = Fake::default();
    let mut p = plan();
    p.embedding.as_mut().unwrap().model = "bge-small-zh-v1.5-int8".into();
    let mut data = [doc("one", "目标"), doc("two", "另一内容")];
    test_run(&p, &data, &mut f, Some(&path))?;
    test_run(&p, &data, &mut f, Some(&path))?;
    assert_eq!(f.inferences, 2);
    data[1] = doc("two", "修改");
    test_run(&p, &data, &mut f, Some(&path))?;
    assert_eq!(f.inferences, 4);
    Ok(())
}
#[test]
fn classification_uses_task_heads_and_offsets() -> Result<()> {
    let docs = [doc("a", "🙂张三提到环境"), doc("b", "")];
    let p = Plan {
        ner: true,
        sentiment: true,
        labels: vec!["机械".into(), "环境".into()],
        stance: "谈论环境问题".into(),
        ..Default::default()
    };
    let out = test_run(&p, &docs, &mut Fake::default(), None)?;
    assert_eq!(out.tables["semantic_ner"][0]["start_byte"], 4);
    assert_eq!(out.tables["semantic_ner"][0]["entity"], "张三");
    assert_eq!(out.tables["semantic_sentiment"][0]["sentiment"], "正向");
    assert_eq!(out.tables["semantic_zero_shot"][0]["label"], "环境");
    assert_eq!(out.tables["semantic_stance"][0]["stance"], "支持");
    assert_eq!(out.details["semantic_ner"]["empty_documents"], 1);
    Ok(())
}
#[test]
fn sentence_search_and_reranking_propagate_original_ids() -> Result<()> {
    let mut p = plan();
    p.embedding.as_mut().unwrap().unit = Unit::Sentence;
    p.analysis.search = true;
    p.query = "水".into();
    p.rerank = true;
    let out = test_run(
        &p,
        &[doc("id", "河流。水资源。")],
        &mut Fake::default(),
        None,
    )?;
    assert_eq!(out.tables["semantic_embedding"].len(), 2);
    assert_eq!(out.tables["semantic_search"][0]["unit_id"], "id#2");
    assert_eq!(out.tables["semantic_rerank"][0]["unit_id"], "id#1");
    assert_eq!(out.tables["semantic_rerank"][0]["doc_id"], "id");
    Ok(())
}

#[test]
fn tokenizer_overflow_resplits_original_offsets_and_complete_label_groups() -> Result<()> {
    let mut p = Plan {
        ner: true,
        sentiment: true,
        labels: vec!["环境".into(), "教育".into()],
        stance: "环境".into(),
        ..plan()
    };
    p.analysis.search = true;
    p.query = "河流".into();
    p.rerank = true;
    let docs = [doc("doc", "天气很好。张三河流。")];
    let mut f = Fake {
        max_chars: Some(5),
        ..Default::default()
    };
    let output = test_run(&p, &docs, &mut f, None)?;
    assert_eq!(output.tables["semantic_embedding"][0]["windows"], 2);
    let batches = output.details["batches"].as_array().unwrap();
    assert!(
        batches
            .iter()
            .any(|b| b["truncated"] == 1 && b["inferred"] == 0)
    );
    for batch in batches {
        let accounted = ["truncated", "inferred", "repeated", "cache_hits"]
            .iter()
            .map(|k| batch[k].as_u64().unwrap())
            .sum::<u64>();
        assert_eq!(batch["inputs"], accounted);
    }
    assert_eq!(
        output.tables["semantic_ner"][0]["start_byte"],
        "天气很好。".len()
    );
    assert_eq!(output.tables["semantic_zero_shot"][0]["windows"], 2);
    assert_eq!(output.tables["semantic_zero_shot"][0]["label"], "环境");
    assert_eq!(output.tables["semantic_stance"][0]["stance"], "支持");
    assert_eq!(output.tables["semantic_rerank"][0]["snippet"], "张三河流。");
    assert_eq!(
        output.tables["semantic_rerank"][0]["match_start_byte"],
        "天气很好。".len()
    );
    assert_eq!(
        output.tables["semantic_rerank"][0]["match_end_byte"],
        docs[0].text.len()
    );
    Ok(())
}
#[test]
fn versions_and_invalid_inputs_are_rejected_before_work() -> Result<()> {
    let mut p = plan();
    p.bind()?;
    assert_eq!(p.model_versions.len(), 1);
    p.model_versions.values_mut().next().unwrap().clear();
    assert!(p.validate().is_err());
    assert!(
        Plan {
            rerank: true,
            ..plan()
        }
        .validate()
        .is_err()
    );
    assert!(
        Plan {
            stance: " ".into(),
            ..plan()
        }
        .validate()
        .is_err()
    );
    let mut f = Fake::default();
    let failed = analyze(
        &plan(),
        &[doc("1", "x")],
        &mut f,
        Context {
            cache: None,
            refresh: None,
            check: &|| anyhow::bail!("stop"),
            progress: &mut |_, _| {},
            tokenize: &|_| vec![],
        },
    );
    assert!(failed.is_err());
    assert_eq!(f.inferences, 0);
    Ok(())
}
