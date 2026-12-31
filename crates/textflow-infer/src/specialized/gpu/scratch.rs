//! Device activations are shared by consecutive waves. Each host slot owns
//! separate metadata and readback storage. Publish only a complete set.
use super::{
    GpuEncoder,
    vk::{
        Buffer, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
    },
};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy)]
struct Sizes {
    act32: u64,
    act16: u64,
    meta: u64,
    out: u64,
}

impl Sizes {
    fn new(m_pad: usize, b_pad: usize, d: usize, out_dim: usize, cls: bool, coop: bool) -> Self {
        let activations = if coop {
            m_pad * d * 2 + b_pad * d
        } else {
            m_pad * d * 10 + b_pad * d * 2
        };
        let half = if coop {
            (m_pad * (d / 4) * 5 + b_pad * (d / 4)) * 8
        } else {
            0
        };
        let meta = m_pad * 6 + b_pad * 2;
        let out = if cls { b_pad } else { m_pad } * out_dim;
        Self {
            act32: (activations * 4).max(64) as u64,
            act16: half.max(64) as u64,
            meta: (meta * 4).max(64) as u64,
            out: (out * 4).max(64) as u64,
        }
    }

    fn check(&self, max_range: u64) -> Result<()> {
        ensure!(
            [self.act32, self.act16, self.meta, self.out]
                .into_iter()
                .all(|n| n.next_multiple_of(16) <= max_range),
            "波次临时缓冲超出设备 maxStorageBufferRange 上限 ({max_range} B)"
        );
        Ok(())
    }
}

pub(super) struct Scratch<B = Buffer> {
    act32: B,
    act16: B,
    pub(super) meta: [B; 2],
    pub(super) out: B,
    pub(super) readback: [B; 2],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Usage {
    Activation,
    Metadata,
    Output,
    Readback,
}

impl<B> Scratch<B> {
    /// Retain buffers with enough space. Drop an undersized buffer before
    /// allocating its replacement. An error drops the partial set and leaves
    /// no bindings eligible for reuse, even if the next request is smaller.
    fn reserve(
        current: &mut Option<Self>,
        need: Sizes,
        bytes: impl Fn(&B) -> u64,
        mut allocate: impl FnMut(Usage, u64) -> Result<B>,
    ) -> Result<bool> {
        if current.as_ref().is_some_and(|s| {
            bytes(&s.act32) >= need.act32
                && bytes(&s.act16) >= need.act16
                && bytes(&s.meta[0]) >= need.meta
                && bytes(&s.out) >= need.out
        }) {
            return Ok(false);
        }

        let (a32, a16, [m0, m1], out, [r0, r1]) = match current.take() {
            Some(s) => (
                Some(s.act32),
                Some(s.act16),
                s.meta.map(Some),
                Some(s.out),
                s.readback.map(Some),
            ),
            None => (None, None, [None, None], None, [None, None]),
        };
        let mut get = |old: Option<B>, usage, size| {
            if let Some(buffer) = old.filter(|b| bytes(b) >= size) {
                Ok(buffer)
            } else {
                allocate(usage, size)
            }
        };
        *current = Some(Self {
            act32: get(a32, Usage::Activation, need.act32)?,
            act16: get(a16, Usage::Activation, need.act16)?,
            meta: [
                get(m0, Usage::Metadata, need.meta)?,
                get(m1, Usage::Metadata, need.meta)?,
            ],
            out: get(out, Usage::Output, need.out)?,
            readback: [
                get(r0, Usage::Readback, need.out)?,
                get(r1, Usage::Readback, need.out)?,
            ],
        });
        Ok(true)
    }
}

impl GpuEncoder {
    pub(super) fn ensure_scratch(
        &mut self,
        m_pad: usize,
        b_pad: usize,
        max_meta_bytes: u64,
    ) -> Result<()> {
        let mut need = Sizes::new(
            m_pad,
            b_pad,
            self.profile.width,
            self.model.dimensions,
            self.profile.cls,
            self.ctx.coop_mat(),
        );
        need.meta = need.meta.max(max_meta_bytes);
        let ctx = &self.ctx;
        need.check(ctx.max_storage_buffer_range())?;
        let changed = Scratch::reserve(
            &mut self.scratch,
            need,
            |b| b.size,
            |usage, bytes| match usage {
                Usage::Activation => {
                    ctx.alloc_device_buffer(bytes, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT)
                }
                Usage::Metadata => {
                    ctx.alloc_host_upload_buffer(bytes, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT)
                }
                Usage::Output => ctx.alloc_device_buffer(
                    bytes,
                    VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
                ),
                Usage::Readback => {
                    ctx.alloc_host_readback_buffer(bytes, VK_BUFFER_USAGE_TRANSFER_DST_BIT)
                }
            },
        )?;
        if changed {
            let scratch = self.scratch.as_ref().context("Vulkan 工作缓冲未准备好")?;
            for (slot, meta) in scratch.meta.iter().enumerate() {
                ctx.update_bindings_slot(
                    slot,
                    [
                        &self.w16_buf,
                        &self.params_buf,
                        &self.word_buf,
                        &scratch.act32,
                        &scratch.act16,
                        meta,
                        &scratch.out,
                    ],
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn device_limits_include_padding_and_both_precision_paths() {
        let coop = Sizes::new(64, 64, 512, 512, true, true);
        let tiled = Sizes::new(64, 64, 512, 512, true, false);
        assert!(coop.act16 > tiled.act16);
        assert_eq!(tiled.act16, 64);
        assert_eq!(tiled.act32, (64 * 512 * 10 + 64 * 512 * 2) * 4);
        assert_eq!(coop.act32, (64 * 512 * 2 + 64 * 512) * 4);
        assert!(coop.act32 * 100 <= tiled.act32 * 60);
        assert_eq!(coop.out, 64 * 512 * 4);
        assert!(coop.check(coop.act32).is_ok());
        assert!(coop.check(coop.act32 - 1).is_err());
        assert!(tiled.check(tiled.act32).is_ok());
        assert!(tiled.check(tiled.act32 - 1).is_err());
        let mut unaligned = coop;
        unaligned.meta = coop.act32 + 1;
        assert!(unaligned.check(unaligned.meta).is_err());
    }

    #[test]
    fn every_partial_allocation_releases_buffers_and_forces_a_full_retry() {
        struct Allocation<'a> {
            size: u64,
            live: &'a Cell<usize>,
        }
        impl Drop for Allocation<'_> {
            fn drop(&mut self) {
                self.live.set(self.live.get() - 1);
            }
        }
        for fault in 0..7 {
            let live = Cell::new(0);
            let mut current = None;
            let small = Sizes::new(64, 64, 512, 512, true, true);
            let large = Sizes::new(128, 128, 512, 512, true, true);
            let reserve = |slot: &mut Option<_>, size, fail| {
                let mut calls = 0;
                let changed = Scratch::reserve(
                    slot,
                    size,
                    |b: &Allocation| b.size,
                    |_, size| {
                        ensure!(calls != fail, "injected allocation failure");
                        calls += 1;
                        live.set(live.get() + 1);
                        assert!(
                            live.get() <= 7,
                            "replaced before releasing the old allocation"
                        );
                        Ok(Allocation { size, live: &live })
                    },
                )?;
                Ok::<_, anyhow::Error>((changed, calls))
            };
            assert_eq!(reserve(&mut current, small, 7).unwrap(), (true, 7));
            assert!(reserve(&mut current, large, fault).is_err());
            assert!(current.is_none());
            assert_eq!(live.get(), 0);
            assert_eq!(reserve(&mut current, small, 7).unwrap(), (true, 7));
            assert_eq!(reserve(&mut current, small, 0).unwrap(), (false, 0));
            let mut output_only = small;
            output_only.out *= 2;
            assert_eq!(reserve(&mut current, output_only, 7).unwrap(), (true, 3));
            assert_eq!(live.get(), 7);
        }
    }
}
