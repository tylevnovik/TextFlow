//! Protocol 2 uses one LF-terminated JSON object per frame. The LF is outside
//! the payload limit. No partial frame is handed to a parser or sent to a peer.
use crate::FRAME_BYTES;
use std::io::{self, BufRead, Read, Write};

/// An empty stream between frames is a clean shutdown. EOF inside a frame
/// and a payload exceeding the limit have distinct error kinds.
pub fn read<'a>(input: &mut impl BufRead, buf: &'a mut Vec<u8>) -> io::Result<Option<&'a [u8]>> {
    buf.clear();
    let n = input
        .by_ref()
        .take(FRAME_BYTES as u64 + 1)
        .read_until(b'\n', buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() != Some(&b'\n') {
        let kind = if n > FRAME_BYTES {
            io::ErrorKind::FileTooLarge
        } else {
            io::ErrorKind::UnexpectedEof
        };
        return Err(kind.into());
    }
    Ok(Some(&buf[..n - 1]))
}

/// Serialize into a reusable buffer, stopping at the limit even when JSON
/// escaping expands the input. Finish only after serialization succeeds.
pub struct Writer<'a>(&'a mut Vec<u8>);

impl<'a> Writer<'a> {
    pub fn new(buf: &'a mut Vec<u8>) -> Self {
        buf.clear();
        Self(buf)
    }

    pub fn finish(self) -> &'a [u8] {
        self.0.push(b'\n');
        self.0
    }
}

impl Write for Writer<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > FRAME_BYTES - self.0.len() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_distinguish_shutdown_from_truncation_and_preserve_the_next_request() {
        let mut input = &b"{}\n[]\n"[..];
        let mut buf = Vec::new();
        assert_eq!(read(&mut input, &mut buf).unwrap(), Some(&b"{}"[..]));
        assert_eq!(read(&mut input, &mut buf).unwrap(), Some(&b"[]"[..]));
        assert_eq!(read(&mut input, &mut buf).unwrap(), None);
        assert_eq!(
            read(&mut &b"{}"[..], &mut buf).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn one_lf_is_allowed_after_exactly_the_payload_limit_in_both_directions() {
        let mut buf = Vec::new();
        let mut writer = Writer::new(&mut buf);
        io::copy(&mut io::repeat(b'a').take(FRAME_BYTES as u64), &mut writer).unwrap();
        let mut output = Vec::new();
        let mut line = writer.finish();
        assert_eq!(
            read(&mut line, &mut output).unwrap().unwrap().len(),
            FRAME_BYTES
        );
        assert!(line.is_empty());
        buf[FRAME_BYTES] = b'b';
        buf.push(b'\n');
        let mut line = buf.as_slice();
        assert_eq!(
            read(&mut line, &mut output).unwrap_err().kind(),
            io::ErrorKind::FileTooLarge
        );
        assert_eq!(line, b"\n");
        let mut writer = Writer::new(&mut output);
        writer.write_all(&buf[..FRAME_BYTES]).unwrap();
        assert_eq!(
            writer.write_all(b"b").unwrap_err().kind(),
            io::ErrorKind::FileTooLarge
        );
        let mut writer = Writer::new(&mut output);
        writer.write_all(b"{}").unwrap();
        assert_eq!(writer.finish(), b"{}\n");
    }
}
