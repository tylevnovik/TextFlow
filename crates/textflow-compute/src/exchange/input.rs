//! Measure JSON after decompression, including requests streamed over a pipe.
//! This is an admission estimate, not a bound on allocations by serde.
use crate::{
    Document,
    resources::{Budget, bytes, check_read, memory},
};
use anyhow::{Result, ensure};
use serde::de::DeserializeOwned;
use std::{
    io::{self, BufReader, Read},
    time::{Duration, Instant},
};

/// Use the same estimate as a JSON file for the wire buffer, decoder
/// scratch space and owned data. Recheck the live reserve during long reads
/// without charging already allocated buffers a second time.
pub struct JsonBudget {
    initial: Budget,
    sampled: Instant,
    sampled_at: u64,
    window: u64,
}

impl JsonBudget {
    pub fn new(initial: Budget) -> Self {
        Self {
            initial,
            sampled: Instant::now(),
            sampled_at: 0,
            // Very short JSON records can expand into full Document
            // structs. Use a smaller unchecked window under pressure.
            // This changes the parser's buffering, never the size limit.
            window: initial
                .usable_bytes
                .map_or(u64::MAX, |n| (n / size_of::<Document>() as u64).max(1)),
        }
    }

    pub(super) fn window(&self, maximum: usize) -> usize {
        self.window.min(maximum as u64) as usize
    }

    /// Keep fast slice decoding when even densely packed records fit.
    /// Otherwise sample headroom between chunks while serde builds objects.
    pub fn decode<T: DeserializeOwned>(&self, data: &[u8]) -> serde_json::Result<T> {
        if data.len() as u64 <= self.window {
            serde_json::from_slice(data)
        } else {
            serde_json::from_reader(BufReader::with_capacity(
                128 << 10,
                measured(data, self.initial),
            ))
        }
    }

    pub fn check(&mut self, decoded: u64) -> Result<()> {
        check_read(self.initial, decoded.saturating_mul(6), "解析 JSON 请求")?;
        if decoded.saturating_sub(self.sampled_at) >= self.window
            || self.sampled.elapsed() >= Duration::from_millis(250)
        {
            self.sampled = Instant::now();
            self.sampled_at = decoded;
            if let Some(ram) = memory() {
                ensure!(
                    ram.available_bytes >= self.initial.reserve_bytes,
                    "读取 JSON 请求时系统可用内存只剩 {}，低于预留的 {}。请释放内存后重试。",
                    bytes(ram.available_bytes),
                    bytes(self.initial.reserve_bytes)
                );
            }
        }
        Ok(())
    }
}

pub(super) fn measured(input: impl Read, budget: Budget) -> impl Read {
    struct Measured<R> {
        input: R,
        guard: JsonBudget,
        decoded: u64,
    }
    impl<R: Read> Read for Measured<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let size = self.guard.window(buf.len().min(128 << 10));
            let n = self.input.read(&mut buf[..size])?;
            if n > 0 {
                self.decoded = self.decoded.saturating_add(n as u64);
                self.guard.check(self.decoded).map_err(io::Error::other)?;
            }
            Ok(n)
        }
    }
    Measured {
        input,
        guard: JsonBudget::new(budget),
        decoded: 0,
    }
}

#[test]
fn a_tight_window_checks_dense_input_during_deserialization_without_limiting_its_length() {
    let wire = format!("[{}{{}}]", "{},".repeat(511));
    let mut budget = Budget {
        usable_bytes: Some(6 * wire.len() as u64),
        ..Default::default()
    };
    let guard = JsonBudget::new(budget);
    assert!(guard.window(wire.len()) < wire.len());
    let rows: Vec<Document> = guard.decode(wire.as_bytes()).unwrap();
    assert_eq!(rows.len(), 512);
    budget.usable_bytes = Some(6 * wire.len() as u64 - 1);
    let error = JsonBudget::new(budget)
        .decode::<Vec<Document>>(wire.as_bytes())
        .unwrap_err();
    assert!(error.is_io() && error.to_string().contains("内存预算不足"));
}
