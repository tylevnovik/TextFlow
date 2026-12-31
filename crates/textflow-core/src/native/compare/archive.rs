//! Read a historical table row by row. A preview may be incomplete and
//! result_tables belongs to the most recent run, not to this comparison.
use crate::native::store::archive::TableRef;
use flate2::read::GzDecoder;
use rusqlite::Connection;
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
    let (expected, bytes) = TableRef::from_record(run, artifact)
        .ok()?
        .read(db, None, None)
        .ok()?;
    let mut de = serde_json::Deserializer::from_reader(BufReader::new(GzDecoder::new(&bytes[..])));
    (&mut de)
        .deserialize_seq(Table(expected, consume, PhantomData::<T>))
        .ok()?;
    de.end().ok()
}
