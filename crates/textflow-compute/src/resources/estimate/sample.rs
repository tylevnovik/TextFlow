//! The admission check sees supplied words, but must not build an actual
//! vocabulary or a co-occurrence graph. Store at most 192 KiB of fingerprints
//! and only keep the resulting cardinalities in a reusable forecast.
use super::{InputSize, Options, Query, selected};
use crate::KeywordMethod;
use std::hash::{DefaultHasher, Hash, Hasher};

const LIMIT: u64 = 8192;

fn needed(o: &Options) -> bool {
    std::iter::once(o)
        .chain(o.analysis_passes.iter().map(|p| &p.options))
        .any(|p| {
            p.cooccurrence
                || (p.keywords
                    && matches!(
                        p.keyword_method,
                        KeywordMethod::CValue | KeywordMethod::NcValue
                    ))
        })
}

fn fingerprint(token: &str) -> u64 {
    let bytes = token.as_bytes();
    let mut hash = DefaultHasher::new();
    // Even an unvalidated token cannot turn a bounded probe into a full
    // scan of an arbitrarily long string.
    if bytes.len() <= 128 {
        bytes.hash(&mut hash);
    } else {
        bytes.len().hash(&mut hash);
        hash.write(&bytes[..64]);
        hash.write(&bytes[bytes.len() - 64..]);
    }
    hash.finish()
}

/// Approximate the unseen tail from singleton and doubleton frequencies.
/// A finite extrapolation of the Chao1 missing-species term avoids assuming
/// every singleton stays unique in a much larger stream. With no doubletons
/// the limiting slope is the observed fraction of singletons.
fn distinct<T: Ord>(values: &mut [T], total: u64) -> u64 {
    values.sort_unstable();
    let mut seen = 0_u64;
    let (mut once, mut twice) = (0_u64, 0_u64);
    for cluster in values.chunk_by(|a, b| a == b) {
        seen += 1;
        once += u64::from(cluster.len() == 1);
        twice += u64::from(cluster.len() == 2);
    }
    let size = values.len() as u64;
    if total <= size || once == 0 {
        return seen;
    }
    let growth = (total - size) as f64 / size as f64;
    let rate = (2 * twice) as f64 / once as f64;
    let extra = if twice == 0 {
        growth * once as f64
    } else {
        -(-growth * rate).exp_m1() * once as f64 / rate
    };
    seen.saturating_add(extra.round() as u64).min(total)
}

pub(super) fn inspect(query: &Query, input: &mut InputSize) {
    let Some(total) = input.tokens.filter(|&n| n > 0) else {
        return;
    };
    if !needed(&query.options) && !query.options.text_routes.iter().any(|r| needed(&r.options)) {
        return;
    }
    let samples = total.min(LIMIT);
    // One deterministic, jittered position per stratum. Regular strides
    // alias periodic text and fixed-width documents. Only document lengths
    // and the chosen token plus its same-document successor are read here.
    let mut random = 0x9e37_79b9_u32;
    let bound = |i: u64| (u128::from(i) * u128::from(total) / u128::from(samples)) as u64;
    let mut positions = (0..samples)
        .map(|i| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let start = bound(i);
            let span = bound(i + 1) - start;
            start + ((u128::from(random) * u128::from(span)) >> 32) as u64
        })
        .peekable();
    let mut words = Vec::with_capacity(samples as usize);
    let mut pairs = Vec::with_capacity(samples as usize);
    let (mut offset, mut adjacent) = (0_u64, 0_u64);
    for doc in &query.documents {
        let row = selected(query.stage, doc);
        let len = row.len() as u64;
        let end = offset.saturating_add(len);
        adjacent = adjacent.saturating_add(len.saturating_sub(1));
        while let Some(pos) = positions.next_if(|&p| p < end) {
            let index = (pos - offset) as usize;
            let word = fingerprint(&row[index]);
            words.push(word);
            if let Some(next) = row.get(index + 1) {
                pairs.push((word, fingerprint(next)));
            }
        }
        offset = end;
    }
    input.sampled_vocabulary = Some(distinct(&mut words, total));
    if adjacent == 0 || !pairs.is_empty() {
        input.sampled_bigrams = Some(distinct(&mut pairs, adjacent));
    }
}
