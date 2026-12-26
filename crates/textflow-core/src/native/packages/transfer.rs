//! A project may contain one huge attachment or thousands of small files.
//! Check every bounded block, but update the foreground only once per percent.
use super::Task;
use anyhow::{Result, ensure};
use std::io::{Read, Write};

pub(super) struct Transfer {
    buffer: Vec<u8>,
    total: u128,
    done: u128,
    percent: u8,
    start: f32,
    label: &'static str,
}

impl Transfer {
    pub fn new(total: u128, start: f32, label: &'static str) -> Self {
        Self {
            buffer: vec![0; 256 * 1024],
            total,
            done: 0,
            percent: 0,
            start,
            label,
        }
    }

    pub fn copy(
        &mut self,
        task: &mut Task<'_>,
        mut from: impl Read,
        mut to: impl Write,
        length: u64,
    ) -> Result<()> {
        let mut remaining = length;
        loop {
            task.control.check()?;
            // Read through EOF to validate the ZIP checksum. Reject an
            // oversized stream before writing bytes past the declared end.
            let count = match from.read(&mut self.buffer) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if count == 0 {
                break;
            }
            ensure!(count as u64 <= remaining, "项目文件超过预期长度");
            remaining -= count as u64;
            to.write_all(&self.buffer[..count])?;
            self.done += count as u128;
            ensure!(self.done <= self.total, "项目文件总长度不一致");
            let percent = (self.done * 100 / self.total) as u8;
            if percent > self.percent {
                self.percent = percent;
                task.step(
                    self.start + (0.87 - self.start) * f32::from(percent) / 100.,
                    format!("{} · {}%", self.label, percent),
                )?;
            }
        }
        ensure!(remaining == 0, "项目文件比预期短");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use textflow_compute::{RunControl, Stopped};
    #[test]
    fn interrupted_large_member_leaves_the_rest_unread() {
        let mut bytes = Transfer::new(40 << 20, 0.2, "复制");
        let watch = RunControl::watched();
        let mut cancel = |_| {
            watch.request_stop();
        };
        let mut task = Task::start(&watch, &mut cancel);
        let mut staged = vec![];
        let result = bytes.copy(
            &mut task,
            std::io::repeat(0).take(40 << 20),
            &mut staged,
            40 << 20,
        );
        assert!(result.is_err_and(|e| e.is::<Stopped>()));
        assert!((1..=(512 << 10)).contains(&staged.len()));
    }

    #[test]
    fn declared_size_is_checked_for_truncated_and_long_streams() {
        for length in [0, 1, 3] {
            let watch = RunControl::watched();
            let mut emit = |_| {};
            let mut task = Task::start(&watch, &mut emit);
            let mut staged = vec![];
            let mut bytes = Transfer::new(length as u128, 0.2, "恢复");
            assert!(
                bytes
                    .copy(&mut task, &b"xx"[..], &mut staged, length)
                    .is_err()
            );
            assert!(staged.len() as u64 <= length);
        }
    }
}
