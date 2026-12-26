//! Forward all writes unchanged while retaining an optional small copy.
//! A zero limit disables capture. Never return an incomplete prefix as a hit.
use std::io::{self, Write};

pub struct LimitedCopy<W> {
    inner: W,
    limit: usize,
    bytes: Option<Vec<u8>>,
}
impl<W> LimitedCopy<W> {
    pub fn new(inner: W, limit: usize) -> Self {
        Self {
            inner,
            limit,
            bytes: (limit > 0).then(Vec::new),
        }
    }
    /// Call once after the outer writer has successfully finished and flushed.
    pub fn take(&mut self) -> Option<Box<[u8]>> {
        self.bytes.take().map(Vec::into_boxed_slice)
    }
}
impl<W: Write> Write for LimitedCopy<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(data)?;
        if let Some(buf) = self.bytes.as_mut() {
            if n <= self.limit - buf.len() {
                buf.extend_from_slice(&data[..n])
            } else {
                self.bytes = None
            }
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_capture_bytes_the_writer_accepted() -> io::Result<()> {
        let mut sink = [0u8; 4];
        let mut tee = LimitedCopy::new(&mut sink[..], 4);
        assert_eq!(tee.write(b"abcde")?, 4);
        assert_eq!(tee.take().as_deref(), Some(&b"abcd"[..]));
        assert!(tee.take().is_none());
        assert_eq!(&sink, b"abcd");
        Ok(())
    }
    #[test]
    fn over_budget_does_not_stop_the_stream() -> io::Result<()> {
        for size in [0, 3] {
            let mut output = vec![];
            let mut tee = LimitedCopy::new(&mut output, size);
            tee.write_all(b"abc")?;
            tee.write_all(b"d")?;
            tee.write_all(b"ef")?;
            assert!(tee.take().is_none());
            assert_eq!(output, b"abcdef");
        }
        Ok(())
    }
}
