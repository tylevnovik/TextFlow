//! One immutable manifest entry, token projection and set of originals
//! for a lookup. An index only narrows candidate documents. The ordinary
//! concordance kernel still verifies every position and retained count.
use super::*;

pub(crate) struct Prepared<'a> {
    basis: Basis,
    requested: String,
    cached: &'a CorpusCache,
    postings: Option<HashMap<String, Vec<usize>>>,
}

pub(in crate::native) fn prepare<'a>(
    source: &ProjectSource,
    run: &Value,
    p: &Value,
    cache: &'a mut Option<CorpusCache>,
    scope: CacheScope,
) -> Result<Prepared<'a>> {
    let id = field(p, "run_id");
    let project_id = field(p, "project_id");
    ensure!(
        !id.is_empty()
            && source.matches(project_id)
            && run["run_id"] == id
            && matches!(field(run, "status"), "completed" | "partial"),
        "当前项目或运行记录已变更"
    );
    let root = source.root();
    let requested = field(p, "result_key");
    let mut request = std::borrow::Cow::Borrowed(p);
    let base = textflow_compute::result_base(requested);
    if textflow_compute::KEYWORD_SCOPES.contains(&base) {
        // Resolve phrase boundaries, YAKE text and N-gram prefix counts by
        // the original extractor, never by a similarly named neighboring run.
        let owner = format!("keyword_result{}", &requested[base.len()..]);
        let out = &run["execution_plan"]["analysis_outputs"][requested];
        ensure!(
            out["source"] == owner
                && rows(&run["artifacts"])
                    .iter()
                    .any(|a| a["result_key"] == requested),
            "找不到本次运行中对应的关键词范围表"
        );
        request.to_mut()["result_key"] = owner.into();
    }
    let p = request.as_ref();
    let key = field(p, "result_key");
    let stream = run["execution_plan"]["analysis_outputs"][key]["route"]
        .as_u64()
        .unwrap_or(1);
    let expected = textflow_compute::result_key("filtered_documents", usize::try_from(stream)?);
    let basis = Basis::archived(source, run, p)?;
    let snapshot = store::corpus::Snapshot::for_run(root, run)?;
    let prefixes_applied = run["execution_plan"].get("keyword_prefixes").is_some()
        && phrases::details(&run["execution_plan"], key)
            .is_some_and(textflow_compute::excludes_appended_ngrams);
    let cache_key = CorpusCacheKey {
        project_id: project_id.to_owned(),
        run_id: id.to_owned(),
        stream: store::archive::TableRef::find(run, &expected)?,
        is_yake: basis.yake.is_some(),
        prefixes: prefixes_applied
            .then(|| run["execution_plan"]["keyword_prefixes"][&expected].clone()),
        snapshot,
    };
    let reuse = match cache.as_ref() {
        Some(c) if c.key == cache_key => {
            matches!(scope, CacheScope::Request)
                || (cache_key.snapshot.current(&c.receipt)?
                    && cache_key.stream.current(&source.db()?)?)
        }
        _ => false,
    };
    if !reuse {
        // Release the obsolete projection and any protected handle before
        // opening its replacement, even if decoding that replacement fails.
        *cache = None;
        let (bytes, receipt) = cache_key.snapshot.load()?;
        let orig_vec = if basis.yake.is_some() {
            yake::originals(&bytes)?
        } else {
            serde_json::from_slice(&bytes).context("无法读取原文快照")?
        };
        drop(bytes);
        let mut originals = HashMap::with_capacity(orig_vec.len());
        for mut doc in orig_vec {
            let doc_id = std::mem::take(&mut doc.doc_id);
            ensure!(
                !doc_id.is_empty() && originals.insert(doc_id, doc).is_none(),
                "正文快照的文档编号缺失或重复"
            );
        }
        let mut words: Vec<Words> = windows::archive_table(source, run, &expected)?;
        // The same snapshot may be interpreted with different year fields
        // upstream of each token stream. Keep the corpus snapshot unchanged.
        for w in &words {
            if let Some(y) = w.year
                && let Some(d) = originals.get_mut(&w.doc_id)
            {
                d.year = Some(y);
            }
        }
        prefixes::apply(
            cache_key.snapshot.directory(),
            &run["execution_plan"],
            key,
            &expected,
            &mut words,
        )?;
        let words = words
            .into_iter()
            .map(|w| (w.doc_id, w.filtered_tokens))
            .collect();
        *cache = Some(CorpusCache {
            key: cache_key,
            receipt,
            originals,
            words,
        });
    }

    Ok(Prepared {
        basis,
        requested: requested.to_string(),
        cached: cache.as_ref().context("找不到原文快照")?,
        postings: None,
    })
}

impl Prepared<'_> {
    /// Only exact retained tokens can use this index. Phrases, metadata and
    /// windows keep their own lookup semantics. Limit additional index storage
    /// and fall back to streaming if the selected terms have too many hits.
    pub(crate) fn index_terms<'b>(
        &mut self,
        terms: impl Iterator<Item = &'b str>,
        control: &textflow_compute::RunControl,
    ) -> Result<()> {
        ensure!(
            matches!(
                textflow_compute::result_base(&self.requested),
                "frequency_table" | "term_year_table" | "selected_feature_terms"
            ),
            "需要按原始词序计数的结果表"
        );
        let mut by_term = HashMap::new();
        let mut bytes = 0usize;
        for token in terms {
            bytes = bytes.saturating_add(96 + token.len());
            if bytes > 16 << 20 {
                return Ok(());
            }
            by_term.entry(token.to_owned()).or_insert_with(Vec::new);
        }
        let mut refs = 0usize;
        for (index, (_, tokens)) in self.cached.words.iter().enumerate() {
            for (pos, token) in tokens.iter().enumerate() {
                if pos % 4096 == 0 {
                    control.check()?;
                }
                if let Some(docs) = by_term.get_mut(token)
                    && docs.last() != Some(&index)
                {
                    refs += 1;
                    if refs > 400_000 {
                        return Ok(());
                    }
                    docs.push(index);
                }
            }
        }
        self.postings = Some(by_term);
        Ok(())
    }

    pub(crate) fn resolve(&self, target: Target) -> Result<Concordance> {
        let cached = self.cached;
        let basis = &self.basis;
        let id = &cached.key.run_id;
        let requested = &self.requested;
        let phrase = phrases::Keyword::for_target(basis, &target);
        let mut matched_words = Vec::new();
        let mut matched_docs = Vec::new();
        let source: Box<dyn Iterator<Item = &(String, Vec<String>)> + '_> =
            if let Some(postings) = &self.postings {
                let selected = postings
                    .get(&target.term)
                    .context("请求的词项不在本次追溯集合中")?;
                Box::new(selected.iter().map(|&i| &cached.words[i]))
            } else {
                Box::new(cached.words.iter())
            };
        for (doc_id, tokens) in source {
            if target
                .document
                .as_deref()
                .is_some_and(|only| doc_id != only)
            {
                continue;
            }
            let might_match = if let (Some(selected), Some(_)) = (&basis.yake, &phrase) {
                selected.contains_key(doc_id)
            } else if let Some(query) = &phrase {
                let source_text = cached
                    .originals
                    .get(doc_id)
                    .filter(|_| !basis.tokens_only)
                    .and_then(|doc| {
                        Some(textflow_compute::keyword_context(
                            doc.raw_text.as_deref()?,
                            &doc.metadata["extra_metadata"]["_body_breaks"],
                        ))
                    });
                !query.hits(tokens, source_text.as_deref())?.0.is_empty()
            } else {
                let has_first = tokens.iter().any(|t| t == &target.term);
                has_first
                    && target
                        .second
                        .as_deref()
                        .is_none_or(|b| tokens.iter().any(|t| t == b))
            };
            if !might_match {
                continue;
            }
            if let Some(orig) = cached.originals.get(doc_id) {
                let mut cloned = orig.clone();
                cloned.doc_id = doc_id.clone();
                matched_docs.push(cloned);
            }
            matched_words.push((doc_id.clone(), tokens.clone()));
        }
        let mut result = collect(
            target,
            Some(id.to_owned()),
            matched_docs,
            basis,
            matched_words,
        )?;
        requested.clone_into(&mut result.result_key);
        Ok(result)
    }
}
