//! Stream short PCM buffers so gain follows the slider without changing the
//! system mixer, restarting the sentence or touching an archived WAV.
use super::{AtomicU8, Ordering, RunControl};
use anyhow::{Result, ensure};
use std::{
    collections::VecDeque,
    mem::size_of,
    ptr,
    time::{Duration, Instant},
};
use windows_sys::Win32::Media::Audio::{
    HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WAVERR_STILLPLAYING,
    waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader,
    waveOutWrite,
};

const HEADER: u32 = size_of::<WAVEHDR>() as u32;
const RATE: u32 = 24_000;
const BYTES: usize = RATE as usize * 2 / 25; // 40 ms, at most three packets in flight.
const FADE: i32 = 120; // Interpolate volume changes across 5 ms.

fn scale(pcm: &[u8], start: u8, end: u8) -> Box<[u8]> {
    let mut data = pcm.to_vec();
    for (i, pair) in data.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let sample = i32::from(i16::from_le_bytes([pair[0], pair[1]]));
        let t = ((i + 1) as i32).min(FADE);
        let gain = (FADE - t) * i32::from(start) + t * i32::from(end);
        pair.copy_from_slice(&((sample * gain / (100 * FADE)) as i16).to_le_bytes());
    }
    data.into_boxed_slice()
}

struct Device {
    handle: HWAVEOUT,
    pending: VecDeque<(*mut WAVEHDR, Box<[u8]>)>,
}
impl Device {
    fn open() -> Result<Self> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut handle = ptr::null_mut();
        // SAFETY: The format lives through open. No callback or user pointer.
        let status = unsafe { waveOutOpen(&mut handle, WAVE_MAPPER, &format, 0, 0, 0) };
        ensure!(status == 0, "无法播放，请检查默认音频设备（{status}）");
        Ok(Self {
            handle,
            pending: VecDeque::with_capacity(3),
        })
    }
    fn push(&mut self, mut data: Box<[u8]>) -> Result<()> {
        let mut header = Box::new(WAVEHDR {
            lpData: data.as_mut_ptr(),
            dwBufferLength: data.len() as u32,
            ..Default::default()
        });
        // SAFETY: Both allocations remain at stable addresses until the driver
        // releases the prepared header. Only winmm accesses the in-flight header.
        let status = unsafe { waveOutPrepareHeader(self.handle, &mut *header, HEADER) };
        ensure!(status == 0, "无法准备音频缓冲区（{status}）");
        let header = Box::into_raw(header);
        self.pending.push_back((header, data));
        // SAFETY: The queue owns the header and bytes, including on write error.
        let status = unsafe { waveOutWrite(self.handle, header, HEADER) };
        ensure!(status == 0, "无法播放语音（{status}）");
        Ok(())
    }
    fn release(&mut self) -> Result<bool> {
        let Some(&(header, _)) = self.pending.front() else {
            return Ok(true);
        };
        // SAFETY: This header is still queued on this device. The driver
        // refuses to release it while its audio is still being played.
        let status = unsafe { waveOutUnprepareHeader(self.handle, header, HEADER) };
        if status == WAVERR_STILLPLAYING {
            return Ok(false);
        }
        ensure!(status == 0, "音频设备异常（{status}）");
        self.pending.pop_front();
        // SAFETY: A successful unprepare returns sole ownership to the queue.
        unsafe {
            drop(Box::from_raw(header));
        }
        Ok(true)
    }
}
impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: The handle is private and valid until close. Reset returns
        // pending buffers even when the playback task is cancelled.
        unsafe {
            waveOutReset(self.handle);
        }
        while !self.pending.is_empty() {
            if !matches!(self.release(), Ok(true)) {
                // Never free memory still referenced by a malfunctioning driver.
                std::mem::forget(std::mem::take(&mut self.pending));
                break;
            }
        }
        unsafe {
            waveOutClose(self.handle);
        }
    }
}

/// Keep one `HWAVEOUT` device open across consecutive sentences so phrase
/// boundaries never incur device close/reopen gaps.
pub(super) struct Player {
    device: Device,
    previous: u8,
    progress: Instant,
}

impl Player {
    pub(super) fn open(volume: &AtomicU8) -> Result<Self> {
        Ok(Self {
            device: Device::open()?,
            previous: volume.load(Ordering::Relaxed),
            progress: Instant::now(),
        })
    }

    pub(super) fn push(
        &mut self,
        wav: &[u8],
        control: &RunControl,
        volume: &AtomicU8,
    ) -> Result<()> {
        let mut chunks = wav[44..].chunks(BYTES);
        while !control.is_stopping() {
            if self.device.pending.len() < 3 {
                if let Some(pcm) = chunks.next() {
                    let next = volume.load(Ordering::Relaxed);
                    self.device.push(scale(pcm, self.previous, next))?;
                    self.previous = next;
                    continue;
                }
                break;
            }
            if self.device.release()? {
                self.progress = Instant::now();
            } else {
                ensure!(
                    self.progress.elapsed() < Duration::from_secs(5),
                    "音频设备没有响应"
                );
                std::thread::sleep(Duration::from_millis(6));
            }
        }
        Ok(())
    }

    pub(super) fn finish(mut self, control: &RunControl) -> Result<()> {
        while !control.is_stopping() && !self.device.pending.is_empty() {
            if self.device.release()? {
                self.progress = Instant::now();
            } else {
                ensure!(
                    self.progress.elapsed() < Duration::from_secs(5),
                    "音频设备没有响应"
                );
                std::thread::sleep(Duration::from_millis(6));
            }
        }
        Ok(())
    }
}

pub(super) fn output(wav: &[u8], control: &RunControl, volume: &AtomicU8) -> Result<()> {
    control.check()?;
    let mut player = Player::open(volume)?;
    player.push(wav, control, volume)?;
    player.finish(control)
}

#[test]
fn gain_is_bounded_smooth_and_non_destructive() {
    let bytes = [0x00, 0x80, 0xfc, 0x7f];
    assert_eq!(&*scale(&bytes, 100, 100), &bytes);
    assert_eq!(&*scale(&bytes, 0, 0), &[0; 4]);
    assert_eq!(&*scale(&bytes, 25, 25), &[0x00, 0xe0, 0xff, 0x1f]);
    let ramp = scale(&[0x10, 0x27].repeat(120), 0, 100);
    assert_eq!(i16::from_le_bytes([ramp[0], ramp[1]]), 83);
    assert_eq!(&ramp[238..], &[0x10, 0x27]);
}
