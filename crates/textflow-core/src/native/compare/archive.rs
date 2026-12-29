//! Read a historical table row by row. A preview may be incomplete and
//! result_tables belongs to the most recent run, not to this comparison.
use flate2::read::GzDecoder;
use rusqlite::{Connection, params};
use serde::{
    Deserializer,
    de::{DeserializeOwned, Error, IgnoredAny, SeqAccess, Visitor},
};
use serde_json::Value;
use std::{fmt, io::BufReader, marker::PhantomData};

struct Table<T, F>(usize, F, PhantomData<T>);

impl<'de, T: DeserializeOwned, F: FnMut(T) -> Option<()>> Visitor<'de> for Table<T, F> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a complete archived table")
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<(), A::Error> {
        for _ in 0..self.0 {
            let row = seq
                .next_element::<T>()?
                .ok_or_else(|| A::Error::custom("归档行数不足"))?;
            (self.1)(row).ok_or_else(|| A::Error::custom("归档记录无效"))?;
        }
        if seq.next_element::<IgnoredAny>()?.is_some() {
            return Err(A::Error::custom("归档行数过多"));
        }
        Ok(())
    }
}

/// The consumer's state is usable only if this succeeds through the last row.
pub(super) fn read<T: DeserializeOwned>(
    db: &Connection,
    run: &Value,
    artifact: &Value,
    consume: impl FnMut(T) -> Option<()>,
) -> Option<()> {
    let expected = usize::try_from(artifact["row_count"].as_u64()?).ok()?;
    if artifact["run_id"] != run["run_id"] || artifact["kind"] != "table" {
        return None;
    }
    let bytes: Vec<u8> = db
        .query_row(
            "SELECT payload_json_gz FROM artifacts WHERE artifact_id=?1 AND run_id=?2
            AND node_id=?3 AND kind='table' AND row_count=?4",
            params![
                artifact["artifact_id"].as_str()?,
                run["run_id"].as_str()?,
                artifact["node_id"].as_str()?,
                i64::try_from(expected).ok()?
            ],
            |r| r.get(0),
        )
        .ok()?;
    let mut de = serde_json::Deserializer::from_reader(BufReader::new(GzDecoder::new(&bytes[..])));
    (&mut de)
        .deserialize_seq(Table(expected, consume, PhantomData::<T>))
        .ok()?;
    de.end().ok()
}
