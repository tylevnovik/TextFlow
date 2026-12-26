//! Native single-document YAKE (Campos et al., ECIR 2018).
//! There is no corpus fit. Score each input independently, then publish in
//! input order so parallelism cannot perturb ties or project score rounding.
use super::{candidate, decimal, keywords::Publication};
use crate::{KeywordMethod, Options, RunControl, StageRun, Tables, prepare::Prepared};
use anyhow::Result;
use indexmap::IndexMap;
use rayon::prelude::*;
use regex::Regex;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock},
    time::Instant,
};
use textflow_kernels::runtime;

// Independent, compact function-word lists. The application-level stopword
// dictionary already ran on the body. YAKE still needs title and connector
// words as context, even when they cannot start or end a phrase.
static EN: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "
about above according across after afterwards again against all almost alone along already also although always among amongst and another any anyone anything anyway anywhere are around
away back became because become becomes becoming been before beforehand behind being below beside besides between beyond both but
can cannot could did does doing done down during each either else enough even ever every everyone everything everywhere except few first five following for former found four from further
get give had has have having her here herself him himself his how however its itself just keep last later least less let like made make many may might more most mostly much must
name never new next nine nobody none nor not nothing novel now often old once one only other others otherwise our ours ourselves out over own
part per perhaps put rather same second see several seven should since six some somebody someone something sometimes somewhere still such take ten than that the their theirs them themselves then there therefore these they this those though three through throughout thus too two
under until upon use used using value very was well were what whatever when where whether which while who whom whose why will with within without would yet you your yours yourself yourselves
".split_whitespace().collect()
});

static ZH: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "
一方面 另一方面 其中之一 也就是 具体来说 也就是说 换句话说 以及其他 可以说 实际上 不仅仅 首先是 为什么 怎么样 如果说 事实上 一般来说 所以说 然而却 之所以 所有的 为了使 由于其 越来越".split_whitespace().collect()
});

static PARTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\p{Han}+|[\p{L}\p{M}\p{N}--\p{Han}]+(?:[-’'][\p{L}\p{M}\p{N}--\p{Han}]+)*|[^\s]")
        .unwrap()
});

// Keep the dot in a run of short dotted forms or before an isolated
// lowercase continuation. Ordinary sentence boundaries end a phrase.
fn attached_period(tail: &str) -> bool {
    let Some(after) = tail.strip_prefix('.') else {
        return false;
    };
    let mut parts = after.split_whitespace();
    let Some(next) = parts.next() else {
        return false;
    };
    next.starts_with(char::is_lowercase)
        && if parts.next().is_some() {
            next.ends_with('.')
        } else {
            next.chars().all(char::is_alphabetic)
        }
}

type Phrase = [usize; 3];
const GAP: usize = usize::MAX;

#[derive(Default)]
struct Context {
    unique: usize,
    count: usize,
}
impl Context {
    fn diversity(&self) -> f64 {
        self.unique as f64 / self.count.max(1) as f64
    }
}

#[derive(Default)]
struct Word {
    excluded: bool,
    count: usize,
    uppercase: usize,
    initial: usize,
    sentences: Vec<usize>,
    left: Context,
    right: Context,
    cost: f64,
}
impl Word {
    fn update(&mut self, raw: &str, sentence: usize, head: bool) {
        self.count += 1;
        if self.sentences.last().copied() != Some(sentence) {
            self.sentences.push(sentence);
        }
        if raw.chars().next().is_some_and(char::is_uppercase) {
            if !raw.chars().any(char::is_lowercase) {
                self.uppercase += 1;
            } else if !head {
                self.initial += 1;
            }
        }
    }
    fn measure(&mut self, peak: f64, scale: f64, total: usize) {
        let tf = self.count as f64;
        let casing = self.initial.max(self.uppercase) as f64 / (1. + tf.ln());
        let k = self.sentences.len();
        let middle = (self.sentences[(k - 1) / 2] as f64 + self.sentences[k / 2] as f64) * 0.5;
        let position = (3. + middle).ln().ln();
        let coverage = k as f64 / total as f64;
        let frequency = tf / scale;
        let context = 1. + (self.left.diversity() + self.right.diversity()) * tf / peak;
        self.cost = position * context / (casing + (frequency + coverage) / context);
    }
}

#[derive(Default)]
struct DocumentModel {
    // Keep the displayed spellings distinct even when singular and plural
    // share the same term statistics.
    forms: IndexMap<Arc<str>, usize>,
    words: IndexMap<Arc<str>, Word>,
    links: HashMap<(usize, usize), usize>,
    candidates: IndexMap<Phrase, usize>,
    sentences: usize,
}
impl DocumentModel {
    fn intern(&mut self, token: &str, stops: &HashSet<&str>) -> (usize, usize) {
        let name = token.to_lowercase();
        if let Some((form, _, &term)) = self.forms.get_full(name.as_str()) {
            return (form, term);
        }
        let name = Arc::<str>::from(name);
        let stem = name
            .strip_suffix('s')
            .filter(|base| base.chars().take(3).count() == 3)
            .map_or_else(|| name.clone(), Arc::<str>::from);
        let entry = self.words.entry(stem);
        let term = entry.index();
        entry.or_insert_with_key(|key| Word {
            excluded: key.chars().count() <= 2
                || stops.contains(key.as_ref())
                || stops.contains(name.as_ref()),
            ..Default::default()
        });
        let (form, _) = self.forms.insert_full(name, term);
        (form, term)
    }

    fn parse(text: &str, control: &RunControl) -> Result<Self> {
        let mut model = Self::default();
        let (mut latin, mut han) = (0, 0);
        for c in text.chars() {
            if c.is_ascii_alphabetic() {
                latin += 1;
            } else if ('一'..='鿿').contains(&c) {
                han += 1;
            }
        }
        let stops = if han >= latin { &*ZH } else { &*EN };
        let mut head = true;
        let (mut a, mut b) = (GAP, GAP);
        let mut consumed = 0;
        for (i, m) in PARTS.find_iter(text).enumerate() {
            if i.is_multiple_of(512) {
                control.check()?
            }
            if m.start() < consumed {
                continue;
            }
            let token = m.as_str();
            if !token.chars().any(char::is_alphabetic) {
                if matches!(token, "." | "!" | "?" | "。" | "！" | "？") {
                    head = true;
                }
                (a, b) = (GAP, GAP);
                continue;
            }
            if head {
                model.sentences += 1;
            }
            let token = if attached_period(&text[m.end()..]) {
                consumed = m.end() + 1;
                &text[m.start()..consumed]
            } else {
                token
            };
            let (c, term) = model.intern(token, stops);
            model.words[term].update(token, model.sentences - 1, head);
            head = false;
            if b != GAP {
                let prev = model.forms[b];
                let count = model.links.entry((prev, term)).or_default();
                model.words[prev].right.count += 1;
                model.words[term].left.count += 1;
                if *count == 0 {
                    model.words[prev].right.unique += 1;
                    model.words[term].left.unique += 1;
                }
                *count += 1;
            }
            // Up to three contiguous terms; a stopword can bridge two
            // content words, but is never a valid phrase boundary.
            if !model.words[term].excluded {
                for (start, key) in [(c, [c, GAP, GAP]), (b, [b, c, GAP]), (a, [a, b, c])] {
                    if start != GAP && !model.words[model.forms[start]].excluded {
                        *model.candidates.entry(key).or_default() += 1;
                    }
                }
            }
            (a, b) = (b, c);
        }
        Ok(model)
    }

    fn measure(&mut self) {
        let peak = self.words.values().map(|w| w.count).max().unwrap_or(1) as f64;
        let mut n = 0.;
        let mut mean = 0.;
        let mut squared = 0.;
        for word in self.words.values().filter(|w| !w.excluded) {
            n += 1.;
            let delta = word.count as f64 - mean;
            mean += delta / n;
            squared += delta * (word.count as f64 - mean);
        }
        if n == 0. {
            return;
        }
        let scale = mean + (squared / n).sqrt();
        for word in self.words.values_mut().filter(|w| !w.excluded) {
            word.measure(peak, scale, self.sentences);
        }
    }

    fn cost(&self, key: Phrase, count: usize) -> f64 {
        let [a, b, c] = key.map(|id| if id == GAP { GAP } else { self.forms[id] });
        let mut sum = self.words[a].cost;
        let mut product = sum;
        if b != GAP {
            if self.words[b].excluded {
                let following = self.links[&(a, b)] as f64 / self.words[a].count as f64;
                let preceding = self.links[&(b, c)] as f64 / self.words[c].count as f64;
                let penalty = 1. - following * preceding;
                product *= 1. + penalty;
                sum -= penalty;
            } else {
                sum += self.words[b].cost;
                product *= self.words[b].cost;
            }
        }
        if c != GAP {
            sum += self.words[c].cost;
            product *= self.words[c].cost;
        }
        product / ((1. + sum) * count as f64)
    }

    fn ranked(mut self, limit: usize, control: &RunControl) -> Result<Ranked> {
        if self.candidates.is_empty() {
            return Ok(Vec::new());
        }
        self.measure();
        control.check()?;
        let mut scores = Vec::with_capacity(self.candidates.len());
        for (index, (&key, &count)) in self.candidates.iter().enumerate() {
            if index.is_multiple_of(4096) {
                control.check()?
            }
            scores.push((self.cost(key, count), index));
        }
        let mut accepted = HashMap::<Signature, usize>::new();
        let mut ranked = Vec::new();
        let mut candidates = scores.as_mut_slice();
        let mut seen = HashSet::new();
        while !candidates.is_empty() {
            control.check()?;
            let cmp = |a: &(f64, usize), b: &(f64, usize)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
            let count = limit.saturating_mul(3).max(32).min(candidates.len());
            if count < candidates.len() {
                candidates.select_nth_unstable_by(count, cmp);
            }
            let (best, rest) = candidates.split_at_mut(count);
            best.sort_unstable_by(cmp);
            for &(cost, index) in best.iter() {
                let (&key, _) = self.candidates.get_index(index).unwrap();
                // Track all accepted lengths for the same boundaries and
                // vocabulary without comparing every phrase to the top-k.
                let (signature, len) = self.signature(key);
                let mask = accepted.entry(signature).or_default();
                if *mask & (0b111 << (len - 1)) != 0 {
                    continue;
                }
                *mask |= 1 << len;
                let mut phrase = String::new();
                for id in key.into_iter().take_while(|&id| id != GAP) {
                    if !phrase.is_empty() {
                        phrase.push(' ');
                    }
                    phrase.push_str(self.forms.get_index(id).unwrap().0);
                }
                if let Some(normalized) = candidate(&phrase)
                    && seen.insert(normalized.clone())
                {
                    ranked.push((normalized, decimal(1. / (1. + cost), 1_000_000.)));
                    if ranked.len() >= limit {
                        return Ok(ranked);
                    }
                }
            }
            candidates = rest;
        }
        Ok(ranked)
    }
    fn signature(&self, [a, b, c]: Phrase) -> (Signature, usize) {
        let length = 1 + usize::from(b != GAP) + usize::from(c != GAP);
        let last = [a, b, c][length - 1];
        let mut prefix = self.forms.get_index(a).unwrap().0.chars();
        let suffix = self
            .forms
            .get_index(last)
            .unwrap()
            .0
            .chars()
            .next_back()
            .unwrap();
        // Phrase boundary words always have at least three characters.
        let edges = [prefix.next().unwrap(), prefix.next().unwrap(), suffix];
        let mut vocabulary = [
            a,
            if a == b { GAP } else { b },
            if a == c || b == c { GAP } else { c },
        ];
        vocabulary.sort_unstable();
        (Signature { vocabulary, edges }, length)
    }
}

#[derive(Eq, Hash, PartialEq)]
struct Signature {
    vocabulary: Phrase,
    edges: [char; 3],
}

type Ranked = Vec<(Arc<str>, f64)>;
struct Selection {
    rows: Ranked,
    fallback: bool,
}
fn rank_document(doc: &Prepared, limit: usize, control: &RunControl) -> Result<Selection> {
    control.check()?;
    let mut text = String::from(doc.title.as_ref());
    for token in &doc.tokens {
        text.push(' ');
        text.push_str(token);
    }
    if let Some(field) = &doc.keyword_field {
        text.push(' ');
        text.push_str(field);
    }
    let model = DocumentModel::parse(&text, control)?;
    drop(text);
    let rows = model.ranked(limit, control)?;
    if !rows.is_empty() {
        return Ok(Selection {
            rows,
            fallback: false,
        });
    }
    // The legacy backend ranks by token count when no eligible phrases
    // remain (notably Chinese two-character tokens and short acronyms).
    let mut counts = IndexMap::<&str, usize>::new();
    for token in &doc.tokens {
        *counts.entry(token).or_default() += 1;
    }
    counts.sort_by(|_, a, _, b| b.cmp(a));
    let mut seen = HashSet::new();
    let rows = counts
        .into_iter()
        .take(limit)
        .filter_map(|(term, count)| {
            let keyword = candidate(term)?;
            seen.insert(keyword.clone())
                .then_some((keyword, count as f64))
        })
        .collect::<Ranked>();
    Ok(Selection {
        fallback: !rows.is_empty(),
        rows,
    })
}

pub(super) fn extract(
    docs: &[Prepared],
    options: &Options,
    tables: &mut Tables,
    control: &RunControl,
) -> Result<StageRun> {
    let clock = Instant::now();
    let workers = runtime::threads();
    let mut publication = Publication::default();
    let mut fallback = 0;
    let mut empty = 0;
    let rank = |doc: &Prepared| rank_document(doc, options.top_k_per_doc, control);
    // Limit scratch results to a small number of documents per worker.
    for chunk in docs.chunks((workers * 16).clamp(16, 256)) {
        let rows: Vec<Selection> = if chunk.len() >= 4 && workers > 1 {
            runtime::install(|| chunk.par_iter().map(rank).collect::<Result<Vec<_>>>())?
        } else {
            chunk.iter().map(rank).collect::<Result<Vec<_>>>()?
        };
        for (doc, ranked) in chunk.iter().zip(rows) {
            fallback += usize::from(ranked.fallback);
            empty += usize::from(ranked.rows.is_empty());
            for (i, (term, score)) in ranked.rows.iter().enumerate() {
                publication.push(doc, options, tables, term, *score, i + 1);
            }
        }
    }
    control.check()?;
    publication.finish(options, tables, true);
    let name = if options.keyword_method == KeywordMethod::Auto {
        "自动 · YAKE"
    } else {
        "YAKE"
    };
    let mut run = StageRun::elapsed(clock, name, docs.len(), tables.keyword_result.len());
    run.details = serde_json::json!({
        "requested_keyword_method":options.keyword_method,
        "keyword_method":"yake","max_ngram":3,"context_window":1,
        "deduplicate":"boundary_chars_and_vocabulary","fallback_documents":fallback,"empty_documents":empty,
        "source_fields":["title","filtered_tokens","keyword_field"],
        "score":"1 / (1 + YAKE cost)","fallback_score":"token_frequency"
    });
    Ok(run)
}
