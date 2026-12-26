//! Read compressed rectangular result arrays without materializing all of
//! the uncompressed JSON. Only join dictionaries after each piece has been
//! parsed with the same strict serde visitor as an ordinary table.
use super::*;
use flate2::read::GzDecoder;
use std::io::{self, Read};

impl Builder {
    pub(super) fn parse(bytes: &[u8]) -> Option<Self> {
        let mut decoder = serde_json::Deserializer::from_slice(bytes);
        let mut data = Self::default();
        (&mut decoder).deserialize_seq(&mut data).ok()?;
        decoder.end().ok()?;
        Some(data)
    }
    fn extend(&mut self, part: Self) -> Option<()> {
        if self.count == 0 {
            *self = part;
            return Some(());
        }
        if part.columns.len() != self.columns.len() {
            return None;
        }
        for ((name, distinct, codes), (field, local, chunk)) in
            self.columns.iter_mut().zip(part.columns)
        {
            if *name != field {
                return None;
            }
            let mut remap = Vec::with_capacity(local.len());
            for value in local {
                remap.push(u32::try_from(distinct.insert_full(value).0).ok()?);
            }
            codes.extend(chunk.into_iter().map(|id| remap[id as usize]));
        }
        self.count += part.count;
        Some(())
    }
}

// Replace only a candidate comma with the two synthetic array brackets.
// If it occurred inside a quoted value, one of the fragments cannot parse.
// If it occurred inside a nested structure, that fragment is not rectangular.
// In either case the caller uses the original, general-purpose JSON reader.
fn separator(bytes: &[u8]) -> Option<usize> {
    (bytes.len() / 2..bytes.len()).rev().find(|&i| {
        i > 0
            && bytes[i] == b','
            && bytes[i - 1] == b'}'
            && bytes[i + 1..].iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{')
    })
}

impl Packed {
    pub(crate) fn from_gzip(blob: &[u8], expected: usize) -> io::Result<Option<Self>> {
        Self::from_reader(GzDecoder::new(blob), expected)
    }
    pub(crate) fn from_reader(input: impl Read, expected: usize) -> io::Result<Option<Self>> {
        let workers = if expected >= 32_768 {
            runtime::threads().min(6)
        } else {
            1
        };
        Self::read_parts(input, expected, 2 << 20, workers)
    }
    fn read_parts(
        mut input: impl Read,
        expected: usize,
        size: usize,
        workers: usize,
    ) -> io::Result<Option<Self>> {
        let mut next = Vec::new();
        let mut all = Builder::default();
        loop {
            let mut blocks = Vec::with_capacity(workers);
            let mut eof = false;
            for _ in 0..workers {
                let mut block = Vec::with_capacity(size + 1);
                block.append(&mut next);
                (&mut input)
                    .take((size + 1 - block.len()) as u64)
                    .read_to_end(&mut block)?;
                if block.len() <= size {
                    blocks.push(block);
                    eof = true;
                    break;
                }
                let Some(at) = separator(&block) else {
                    return Ok(None);
                };
                next.push(b'[');
                next.extend_from_slice(&block[at + 1..]);
                block.truncate(at);
                block.push(b']');
                blocks.push(block);
            }
            // Indexed collection and serial remapping preserve the original
            // position of every row and the order of first-seen values.
            let pieces = if blocks.len() > 1 {
                runtime::install(|| {
                    blocks
                        .into_par_iter()
                        .map(|b| Builder::parse(&b))
                        .collect::<Vec<_>>()
                })
            } else {
                vec![Builder::parse(&blocks[0])]
            };
            for item in pieces {
                if item.and_then(|p| all.extend(p)).is_none() || all.count > expected {
                    return Ok(None);
                }
            }
            if eof {
                return Ok(Self::finish(all, expected));
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use serde_json::json;
    use std::io::Write;

    fn assert_same(a: &Packed, b: &Packed) {
        assert_eq!(a.len(), b.len());
        assert!(a.names().eq(b.names()));
        for name in a.names() {
            assert_eq!(a.column(name), b.column(name));
        }
        for i in 0..a.len() {
            assert_eq!(a.row(i), b.row(i));
        }
    }

    #[test]
    fn small_blocks_keep_dictionary_order_and_every_row() -> anyhow::Result<()> {
        let rows = (0..515)
            .map(|i| {
                json!({
                    "词":format!("主题，A{} \"测试\"\n😀", i%13),
                    "doc_id":format!("D{}",i%17),
                    "year":(i%7!=0).then_some(1984+i%41),
                    "tf":i%4,
                    "confidence":(i%100)as f64/200.,
                    "enabled":i%5==0
                })
            })
            .collect::<Vec<_>>();
        let bytes = serde_json::to_vec(&rows)?;
        let direct = Packed::decode(&bytes, rows.len()).unwrap();
        for width in [
            241,
            269,
            321,
            677,
            1775,
            bytes.len() - 1,
            bytes.len(),
            bytes.len() + 1,
        ] {
            for workers in [1, 3, 6] {
                let packed = Packed::read_parts(&bytes[..], rows.len(), width, workers)?.unwrap();
                assert_same(&packed, &direct);
            }
        }
        Ok(())
    }
    #[test]
    fn rejects_cross_block_mismatches_and_never_accepts_a_partial_array() -> anyhow::Result<()> {
        for text in [
            r#"[{"a":1},{"a":2},{"b":3},{"b":4}]"#,
            r#"[{"a":1},{"a":2},{"a":3},{"a":[] }]"#,
            r#"[{"a":1},{"a":2},{"a":3},{"a":4}][]"#,
            r#"[{"a":1},{"a":2},{"a":3},{"a":4},"#,
            r#"[{"a":1},{"a":2},{"a":3},{"a":4}]"#,
        ] {
            for n in [3, 4, 5] {
                let parsed = Packed::read_parts(text.as_bytes(), n, 21, 3)?;
                assert_eq!(
                    parsed.is_some(),
                    Packed::decode(text.as_bytes(), n).is_some(),
                    "{text}"
                );
            }
        }
        let data = serde_json::to_vec(
            &(0..105)
                .map(|_| json!({"x":"引号\"},{\"或}, {文本"}))
                .collect::<Vec<_>>(),
        )?;
        let original = Packed::decode(&data, 105).unwrap();
        for width in 66..99 {
            if let Some(fast) = Packed::read_parts(data.as_slice(), 105, width, 4)? {
                assert_same(&original, &fast);
            }
        }
        Ok(())
    }
    #[test]
    fn checks_gzip_checksum_after_final_row() -> anyhow::Result<()> {
        let mut gz = GzEncoder::new(vec![], Compression::fast());
        gz.write_all(br#"[{"a":1},{"a":2}]"#)?;
        let mut bytes = gz.finish()?;
        assert_eq!(Packed::from_gzip(&bytes, 2)?.unwrap().cell(1, "a"), 2);
        assert!(Packed::from_gzip(&bytes, 3)?.is_none());
        let n = bytes.len();
        assert!(Packed::from_gzip(&bytes[..n - 2], 2).is_err());
        bytes[n - 8] ^= 1;
        assert!(Packed::from_gzip(&bytes, 2).is_err());
        Ok(())
    }
}
