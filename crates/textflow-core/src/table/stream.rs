use anyhow::Result;
use serde::de::{DeserializeOwned, Deserializer, SeqAccess, Visitor};
use std::{
    fmt,
    io::{BufReader, Read},
    marker::PhantomData,
};
use textflow_compute::RunControl;

/// Consume one array element at a time even for wide embeddings and large
/// collections. Decompression, parsing and origin walking are cancellable.
struct Scan<'a, T, F>(&'a RunControl, F, PhantomData<T>);
impl<'de, T: DeserializeOwned, F: FnMut(usize, T) -> Result<()>> Visitor<'de> for Scan<'_, T, F> {
    type Value = usize;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("已归档的记录数组")
    }
    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<usize, A::Error> {
        let mut index = 0;
        while let Some(row) = seq.next_element::<T>()? {
            if index % 128 == 0 {
                self.0.check().map_err(serde::de::Error::custom)?;
            }
            (self.1)(index, row).map_err(serde::de::Error::custom)?;
            index += 1;
        }
        Ok(index)
    }
}
pub(crate) fn scan<T: DeserializeOwned>(
    reader: impl Read,
    control: &RunControl,
    callback: impl FnMut(usize, T) -> Result<()>,
) -> Result<usize> {
    let mut data = serde_json::Deserializer::from_reader(BufReader::new(reader));
    let result = data.deserialize_seq(Scan(control, callback, PhantomData));
    control.check()?;
    let n = result?;
    data.end()?;
    Ok(n)
}
