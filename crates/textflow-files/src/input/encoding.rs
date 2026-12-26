//! Decode to UTF-8 before parsing CSV syntax. Delimiters can occur inside
//! multibyte code points. Malformed input must never become replacement text.
use anyhow::{Result, ensure};
use encoding_rs::{
    BIG5, Decoder, DecoderResult, Encoding, GB18030, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

const BLOCK: usize = 64 * 1024;
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, Eq, PartialEq)]
pub enum TextEncoding {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "utf-8")]
    Utf8,
    #[serde(rename = "gb18030")]
    Gb18030,
    #[serde(rename = "big5")]
    Big5,
    #[serde(rename = "windows-1252")]
    Windows1252,
    #[serde(rename = "utf-16le")]
    Utf16Le,
    #[serde(rename = "utf-16be")]
    Utf16Be,
}

impl TextEncoding {
    fn codec(self) -> &'static Encoding {
        match self {
            Self::Auto | Self::Utf8 => UTF_8,
            Self::Gb18030 => GB18030,
            Self::Big5 => BIG5,
            Self::Windows1252 => WINDOWS_1252,
            Self::Utf16Le => UTF_16LE,
            Self::Utf16Be => UTF_16BE,
        }
    }
}

/// A long ASCII preamble does not prove UTF-8. Preserve incomplete trailing
/// sequences across reads. No full-file allocation for large exports.
fn utf8(file: &mut File, check: &super::Checkpoint) -> Result<bool> {
    let mut buf = vec![0; BLOCK + 4];
    let mut tail = 0;
    loop {
        check.check()?;
        let n = file.read(&mut buf[tail..tail + BLOCK])?;
        if n == 0 {
            return Ok(tail == 0);
        }
        let data = &buf[..n + tail];
        if data.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "检测到空字符，如为无字节顺序标记的 UTF-16，请手动选择编码",
            )
            .into());
        }
        tail = match std::str::from_utf8(data) {
            Ok(_) => 0,
            Err(e) if e.error_len().is_none() => {
                let count = data.len() - e.valid_up_to();
                buf.copy_within(e.valid_up_to()..n + tail, 0);
                count
            }
            Err(_) => return Ok(false),
        }
    }
}

pub(super) fn open(
    path: &Path,
    choice: &mut TextEncoding,
    check: &super::Checkpoint,
) -> Result<Box<dyn Read>> {
    let mut file = File::open(path)?;
    let mut prefix = [0u8; 4];
    let n = file.read(&mut prefix)?;
    ensure!(
        n < 4 || !matches!(prefix, [0xff, 0xfe, 0, 0] | [0, 0, 0xfe, 0xff]),
        "UTF-32 文件请先另存为 UTF-8"
    );
    if let Some((encoding, bom)) = Encoding::for_bom(&prefix[..n]) {
        ensure!(
            *choice == TextEncoding::Auto || choice.codec() == encoding,
            "文件开头标记为 {}，请使用自动识别或选择一致的编码",
            encoding.name()
        );
        *choice = if encoding == UTF_16LE {
            TextEncoding::Utf16Le
        } else if encoding == UTF_16BE {
            TextEncoding::Utf16Be
        } else {
            TextEncoding::Utf8
        };
        file.seek(SeekFrom::Start(bom as u64))?;
    } else {
        file.rewind()?;
        if *choice == TextEncoding::Auto {
            *choice = if utf8(&mut file, check)? {
                TextEncoding::Utf8
            } else {
                TextEncoding::Gb18030
            };
            file.rewind()?;
        }
    }
    if *choice == TextEncoding::Utf8 {
        return Ok(Box::new(BufReader::with_capacity(BLOCK, file)));
    }
    Ok(Box::new(Strict {
        input: BufReader::with_capacity(BLOCK, file),
        decoder: choice.codec().new_decoder_without_bom_handling(),
        bytes: vec![0; BLOCK],
        pos: 0,
        end: 0,
        done: false,
    }))
}

struct Strict {
    input: BufReader<File>,
    decoder: Decoder,
    bytes: Vec<u8>,
    pos: usize,
    end: usize,
    done: bool,
}
impl Read for Strict {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.pos == self.end {
            if self.done {
                return Ok(0);
            }
            let data = self.input.fill_buf()?;
            let last = data.is_empty();
            let (status, used, written) =
                self.decoder
                    .decode_to_utf8_without_replacement(data, &mut self.bytes, last);
            self.input.consume(used);
            match status {
                DecoderResult::Malformed(..) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "存在无法按 {} 解码的内容，请更换文件编码",
                            self.decoder.encoding().name()
                        ),
                    ));
                }
                DecoderResult::InputEmpty if last => self.done = true,
                _ => {}
            }
            self.pos = 0;
            self.end = written;
        }
        let n = out.len().min(self.end - self.pos);
        out[..n].copy_from_slice(&self.bytes[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}
