//! Build the CLI inputs from the same approved texts used by the coach.
//! Test fixtures stay out of both the Studio and standalone Compute archives.
use super::*;

// This is a strict reader for two fixed, hash-checked resources, not a user
// CSV importer. Each record occupies one line and has no escaped fields.
fn records<'a, const N: usize>(
    input: &'a str,
    header: &str,
    prefix: char,
    count: usize,
) -> Result<Vec<[&'a str; N]>> {
    let mut lines = input.lines();
    ensure!(lines.next() == Some(header), "Unexpected {prefix} header");
    let mut out = Vec::with_capacity(count);
    for (offset, line) in lines.enumerate() {
        let id = format!("{prefix}{:02}", offset + 1);
        let fields: [&str; N] = line
            .split(',')
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| anyhow::anyhow!("Unexpected fields in {id}"))?;
        ensure!(
            !line.contains('"') && fields[0] == id && fields.iter().all(|s| !s.trim().is_empty()),
            "Invalid or out-of-order example record {id}"
        );
        out.push(fields);
    }
    ensure!(out.len() == count, "Expected {count} records for {prefix}");
    Ok(out)
}

fn transport(input: &str) -> Result<Value> {
    let mut documents = Vec::new();
    for [id, title, text, year, institution] in
        records::<5>(input, "编号,标题,摘要,年份,机构", 'T', 18)?
    {
        let (source, url) = match (year, institution) {
            ("2018", "交通运输部") => (
                "《城市轨道交通运营管理规定》",
                "https://xxgk.mot.gov.cn/jigou/fgs/202006/t20200623_3307960.html",
            ),
            ("2024", "国务院") => (
                "《城市公共交通条例》",
                "https://www.mee.gov.cn/zcwj/gwywj/202410/t20241024_1090023.shtml",
            ),
            _ => bail!("Unrecognized source of {id}"),
        };
        ensure!(title.starts_with(source), "Check citation for {id}");
        documents.push(json!({
            "doc_id": id, "title": title, "raw_text": text, "source": source,
            "year": year.parse::<u16>()?, "institution": institution,
            "metadata": {"source_url": url}
        }));
    }
    Ok(json!({
        "stage": "raw",
        "documents": documents,
        "rules": [
            {"kind": "phrase_lexicon", "source": "城市轨道交通", "id": "phrase-01"},
            {"kind": "phrase_lexicon", "source": "公共交通", "id": "phrase-02"},
            {"kind": "phrase_lexicon", "source": "轨道交通", "id": "phrase-03"},
            {"kind": "synonym_map", "source": "城市轨道交通", "target": "轨道交通", "id": "synonym-01"},
            {"kind": "stopwords", "source": "应当", "id": "stop-01"}
        ],
        "options": {
            "min_token_length": 2, "min_term_frequency": 1, "cooccurrence_window": 5,
            "min_cooccurrence": 1, "feature_terms": true, "keywords": true,
            "institution_keywords": true, "similarity": true, "document_clusters": true,
            "keyword_clusters": true, "institution_topics": true, "cluster_k": 2,
            "min_similarity": 0.1, "audit": true, "include_tokens": true
        }
    }))
}

fn consumer(input: &str) -> Result<Value> {
    let mut documents = Vec::new();
    for [id, title, text] in records::<3>(input, "id,title,text", 'A', 63)? {
        documents.push(json!({
            "doc_id": id, "title": title, "raw_text": text,
            "source": "中华人民共和国消费者权益保护法（2013年修正）",
            "year": 2013, "institution": "全国人民代表大会常务委员会",
            "metadata": {"source_url": "https://policy.mofcom.gov.cn/claw/clawContent.shtml?id=5018"}
        }));
    }
    Ok(json!({
        "documents": documents,
        "options": {"semantic": {
            "embedding": {"model": "bge-small-zh-v1.5-int8", "export_vectors": false},
            "analysis": {
                "neighbors": true, "duplicates": true, "search": true, "hybrid": true,
                "clusters": true, "cluster_k": 3, "projection": "umap", "topics": true,
                "keywords": true, "min_topic_size": 2, "top_k": 5,
                "keyword_k": 4, "candidate_limit": 12
            },
            "query": "哪些条文提到七日内退货？"
        }}
    }))
}

pub(crate) fn files(root: &Path) -> Result<[(&'static str, String); 3]> {
    let dir = root.join("resources/coach");
    let csv = fs::read_to_string(dir.join("transport.csv"))?;
    let ordinary = transport(&csv)?;
    let semantic = consumer(&fs::read_to_string(dir.join("consumer.csv"))?)?;
    Ok([
        ("example.csv", csv),
        (
            "example.json",
            serde_json::to_string_pretty(&ordinary)? + "\n",
        ),
        (
            "example-semantic.json",
            serde_json::to_string_pretty(&semantic)? + "\n",
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_malformed_or_reordered_example_rows() {
        for bad in [
            "id,text,title\nA01,x,y",
            "id,title,text\nA02,x,y",
            "id,title,text\nA01,,y",
            "id,title,text\nA01,x,\"y\"",
            "id,title,text\nA01,x,y,z",
            "id,title,text\nA01,x,y\nA02,z,w",
        ] {
            assert!(records::<3>(bad, "id,title,text", 'A', 1).is_err(), "{bad}");
        }
    }

    #[test]
    fn requests_use_source_text_without_appending_the_title() -> Result<()> {
        let root = crate::workspace::current_root()?;
        let examples = files(&root)?;
        let dir = root.join("resources/coach");
        assert_eq!(
            examples[0].1,
            fs::read_to_string(dir.join("transport.csv"))?
        );
        for (file, query, count) in [
            ("transport.csv", &examples[1].1, 18),
            ("consumer.csv", &examples[2].1, 63),
        ] {
            let source = fs::read_to_string(dir.join(file))?;
            let request: Value = serde_json::from_str(query)?;
            let docs = request["documents"].as_array().context("No documents")?;
            assert_eq!(docs.len(), count);
            assert_eq!(source.lines().count(), count + 1);
            for (line, doc) in source.lines().skip(1).zip(docs) {
                let mut fields = line.split(',');
                for key in ["doc_id", "title", "raw_text"] {
                    assert_eq!(doc[key].as_str(), fields.next());
                }
                assert!(
                    doc["metadata"]["source_url"]
                        .as_str()
                        .is_some_and(|url| url.starts_with("https://"))
                );
            }
        }
        Ok(())
    }
}
