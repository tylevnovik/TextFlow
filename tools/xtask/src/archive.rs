//! Validate both copies of ZIP metadata before accepting a replay executable.
//! Only the single-volume deflate/store format from our exporters is supported.
use anyhow::{Context, Result, ensure};
use flate2::read::DeflateDecoder;
use std::{collections::HashSet, io::Read, str};

pub fn read_zip(bytes: &[u8], mut visit: impl FnMut(&str, &[u8]) -> Result<()>) -> Result<()> {
    let end = bytes
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .context("Missing ZIP directory")?;
    let word = |at| u16::from_le_bytes([bytes[at], bytes[at + 1]]) as usize;
    let dword = |at| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    ensure!(
        end + 22 <= bytes.len() && end + 22 + word(end + 20) == bytes.len(),
        "Invalid ZIP end"
    );
    let count = word(end + 10);
    let start = dword(end + 16);
    ensure!(
        dword(end + 4) == 0
            && word(end + 8) == count
            && count < 65535
            && start.checked_add(dword(end + 12)) == Some(end),
        "Unsupported ZIP directory"
    );
    let mut cursor = start;
    let mut names = HashSet::new();
    for _ in 0..count {
        let at = cursor;
        ensure!(
            at + 46 <= end && dword(at) == 0x02014b50,
            "Invalid ZIP entry"
        );
        let flags = word(at + 8);
        let method = word(at + 10);
        let compressed = dword(at + 20);
        let size = dword(at + 24);
        let len = word(at + 28);
        let local = dword(at + 42);
        cursor += 46 + len + word(at + 30) + word(at + 32);
        ensure!(
            cursor <= end && flags & 1 == 0 && matches!(method, 0 | 8),
            "Unsupported ZIP entry"
        );
        let name = str::from_utf8(&bytes[at + 46..at + 46 + len])?;
        ensure!(
            !name.is_empty()
                && !name.starts_with('/')
                && !name.contains(['\\', ':', '\0'])
                && name.split('/').all(|part| !matches!(part, "." | "..")),
            "Unsafe ZIP entry {name}"
        );
        ensure!(
            names.insert(name.to_lowercase()),
            "Duplicate ZIP entry {name}"
        );
        ensure!(
            local.checked_add(30 + len).is_some_and(|n| n <= start)
                && dword(local) == 0x04034b50
                && word(local + 8) == method
                && word(local + 6) == flags
                && word(local + 26) == len
                && &bytes[local + 30..local + 30 + len] == name.as_bytes(),
            "ZIP header mismatch"
        );
        let offset = local + 30 + len + word(local + 28);
        ensure!(
            offset.checked_add(compressed).is_some_and(|n| n <= start) && size < u32::MAX as usize,
            "Truncated ZIP entry"
        );
        let raw = &bytes[offset..offset + compressed];
        let mut inflated = Vec::new();
        let payload = if method == 0 {
            raw
        } else {
            DeflateDecoder::new(raw)
                .take(size as u64 + 1)
                .read_to_end(&mut inflated)?;
            &inflated
        };
        ensure!(
            payload.len() == size && crc32fast::hash(payload) as usize == dword(at + 16),
            "ZIP size/CRC mismatch in {name}"
        );
        visit(name, payload)?;
    }
    ensure!(cursor == end, "Invalid ZIP record count");
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    pub(crate) fn zip(parts: &[(&str, &[u8])], method: CompressionMethod) -> Result<Vec<u8>> {
        let mut z = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in parts {
            z.start_file(
                *name,
                SimpleFileOptions::default().compression_method(method),
            )?;
            z.write_all(data)?;
        }
        Ok(z.finish()?.into_inner())
    }

    #[test]
    fn archive_checks_both_headers_paths_sizes_and_checksums() -> Result<()> {
        let test = |data: &[u8]| read_zip(data, |_, _| Ok(()));
        for method in [CompressionMethod::Stored, CompressionMethod::Deflated] {
            let zip = zip(&[("a", b"payload")], method)?;
            let mut entries = Vec::new();
            read_zip(&zip, |name, bytes| {
                entries.push((name.to_owned(), bytes.to_vec()));
                Ok(())
            })?;
            assert_eq!(entries, [("a".to_string(), b"payload".to_vec())]);
            for at in [30, 31] {
                let mut corrupt = zip.clone();
                corrupt[at] ^= 1;
                assert!(test(&corrupt).is_err());
            }
            assert!(test(&zip[..zip.len() - 3]).is_err());
            for name in ["../escape", "/outside", "c:ads", "folder\\bad.exe"] {
                let data = super::tests::zip(&[(name, b"data")], method)?;
                assert!(test(&data).is_err());
            }
        }
        assert!(test(&zip(&[("a", b""), ("A", b"")], CompressionMethod::Stored)?).is_err());
        Ok(())
    }
}
