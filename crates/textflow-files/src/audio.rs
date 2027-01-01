//! Minimal mono PCM16 WAV. Keep partial bytes private until the producer succeeds.
use anyhow::{Result, ensure};
use std::{
    io::{Seek, Write},
    path::Path,
};

pub fn check_wave(rate: u32, wav: &[u8]) -> Result<()> {
    let size = validate(rate, wav.len().saturating_sub(44) as u64)?;
    ensure!(wav[..44] == header(rate, size), "无效的 WAV 头");
    Ok(())
}
fn header(rate: u32, bytes: u32) -> [u8; 44] {
    let mut h =
        *b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\0\0\0\0\0\0\0\0\x02\0\x10\0data\0\0\0\0";
    h[4..8].copy_from_slice(&(36 + bytes).to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * 2).to_le_bytes());
    h[40..44].copy_from_slice(&bytes.to_le_bytes());
    h
}

pub fn wave(rate: u32, pcm: &[u8]) -> Result<Vec<u8>> {
    let size = validate(rate, pcm.len() as u64)?;
    Ok([&header(rate, size)[..], pcm].concat())
}
fn validate(rate: u32, len: u64) -> Result<u32> {
    ensure!(
        (8000..=192000).contains(&rate)
            && len > 0
            && len.is_multiple_of(2)
            && len <= u64::from(u32::MAX - 36),
        "音频格式或长度无效"
    );
    Ok(len as u32)
}

pub fn save(
    path: &Path,
    rate: u32,
    produce: impl FnOnce(&mut dyn Write) -> Result<()>,
) -> Result<u32> {
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(&[0; 44])?;
    produce(&mut file)?;
    let bytes = validate(rate, file.stream_position()?.saturating_sub(44))?;
    file.rewind()?;
    file.write_all(&header(rate, bytes))?;
    file.flush()?;
    file.persist_noclobber(path)?;
    Ok(bytes / 2)
}
#[test]
fn atomic_wave() -> Result<()> {
    let d = tempfile::tempdir()?;
    let p = d.path().join("声音.wav");
    assert!(
        save(&p, 24000, |w| {
            w.write_all(&[1; 10])?;
            anyhow::bail!("cancel")
        })
        .is_err()
    );
    assert!(!p.exists());
    assert_eq!(save(&p, 24000, |w| Ok(w.write_all(&[1; 10])?))?, 5);
    assert!(save(&p, 24000, |w| Ok(w.write_all(&[2; 10])?)).is_err());
    let wav = std::fs::read(p)?;
    assert_eq!(wav, wave(24000, &[1; 10])?);
    check_wave(24000, &wav)?;
    assert!(check_wave(24000, &wav[..4]).is_err());
    assert!(check_wave(16000, &wav).is_err());
    assert!(check_wave(24000, &wav[..50]).is_err());
    Ok(())
}
