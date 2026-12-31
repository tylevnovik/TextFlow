//! There is one outstanding submission at a time. While it runs, the host may
//! record the other command buffer or decode the previous readback. A failed
//! submit can leave an unsignalled fence, so recovery waits for the queue.
use anyhow::Result;

pub(super) trait Queue {
    fn ensure_usable(&self) -> Result<()>;
    fn submit_slot(&self, slot: usize) -> Result<()>;
    fn wait_slot(&self, slot: usize) -> Result<()>;
    /// On failure the device must reject further requests.
    fn drain_or_disable(&self);
}

/// Own the wait obligation from *before* submitting until a successful fence
/// wait. Recording and decoding can return early or unwind in that interval.
pub(super) struct Submission<'a, Q: Queue> {
    queue: &'a Q,
    slot: usize,
    pending: bool,
}

impl<'a, Q: Queue> Submission<'a, Q> {
    pub(super) fn start(queue: &'a Q, slot: usize) -> Result<Self> {
        let guard = Self {
            queue,
            slot,
            pending: true,
        };
        queue.submit_slot(slot)?;
        Ok(guard)
    }

    pub(super) fn wait(mut self) -> Result<()> {
        self.queue.wait_slot(self.slot)?;
        self.pending = false;
        Ok(())
    }
}

impl<Q: Queue> Drop for Submission<'_, Q> {
    fn drop(&mut self) {
        if self.pending {
            self.queue.drain_or_disable();
        }
    }
}

/// Keep the only live submission inside this scope. Record and decode both
/// borrow the same encoder, never concurrently. The queue owns no tensor data.
pub(super) fn execute<T, M>(
    queue: &impl Queue,
    encoder: &mut T,
    waves: &[&[usize]],
    mut record: impl FnMut(&mut T, usize, &[usize]) -> Result<M>,
    mut decode: impl FnMut(&T, usize, &[usize], &M) -> Result<()>,
) -> Result<()> {
    queue.ensure_usable()?;
    let Some((&first, rest)) = waves.split_first() else {
        return Ok(());
    };
    let mut wave = first;
    let mut slot = 0;
    let mut meta = record(encoder, slot, wave)?;
    let mut pending = Submission::start(queue, slot)?;
    for &next in rest {
        let other = slot ^ 1;
        let next_meta = record(encoder, other, next)?;
        pending.wait()?;
        pending = Submission::start(queue, other)?;
        decode(encoder, slot, wave, &meta)?;
        slot = other;
        meta = next_meta;
        wave = next;
    }
    pending.wait()?;
    decode(encoder, slot, wave, &meta)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{bail, ensure};
    use std::cell::{Cell, RefCell};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Step {
        Record(usize),
        Submit(usize),
        Wait(usize),
        Decode(usize),
        Drain,
    }
    use Step::*;

    #[derive(Default)]
    struct Device {
        pending: Cell<Option<usize>>,
        fail: Cell<Option<Step>>,
        fail_drain: Cell<bool>,
        disabled: Cell<bool>,
        log: RefCell<Vec<Step>>,
    }

    impl Device {
        fn step(&self, step: Step) -> Result<()> {
            self.log.borrow_mut().push(step);
            if self.fail.get() == Some(step) {
                self.fail.set(None);
                bail!("injected {step:?}");
            }
            Ok(())
        }

        fn run(&self, waves: &[&[usize]]) -> Result<()> {
            execute(
                self,
                &mut (),
                waves,
                |_, slot, rows| {
                    assert_ne!(self.pending.get(), Some(slot));
                    self.step(Record(slot))?;
                    Ok(rows[0])
                },
                |_, slot, rows, &recorded| {
                    assert_ne!(self.pending.get(), Some(slot));
                    assert_eq!(rows[0], recorded);
                    self.step(Decode(slot))
                },
            )
        }
    }

    impl Queue for Device {
        fn ensure_usable(&self) -> Result<()> {
            ensure!(!self.disabled.get(), "device disabled");
            Ok(())
        }

        fn submit_slot(&self, slot: usize) -> Result<()> {
            // Simulate an error after an uncertain submit. Its fence may
            // never signal, so the error path must not wait on the fence.
            assert!(self.pending.replace(Some(slot)).is_none());
            self.step(Submit(slot))
        }

        fn wait_slot(&self, slot: usize) -> Result<()> {
            assert_eq!(self.pending.get(), Some(slot));
            self.step(Wait(slot))?;
            self.pending.set(None);
            Ok(())
        }

        fn drain_or_disable(&self) {
            self.log.borrow_mut().push(Drain);
            if self.fail_drain.get() {
                self.disabled.set(true);
            } else {
                self.pending.set(None);
            }
        }
    }

    const WAVES: &[&[usize]] = &[&[0, 2], &[3], &[4, 7]];

    #[test]
    fn overlap_host_work_but_not_device_writes() {
        let device = Device::default();
        device.run(&[]).unwrap();
        device.run(WAVES).unwrap();
        assert_eq!(
            *device.log.borrow(),
            [
                Record(0),
                Submit(0),
                Record(1),
                Wait(0),
                Submit(1),
                Decode(0),
                Record(0),
                Wait(1),
                Submit(0),
                Decode(1),
                Wait(0),
                Decode(0),
            ]
        );
        assert!(device.pending.get().is_none());
    }

    #[test]
    fn interrupted_waves_drain_before_retry_and_preserve_the_error() {
        for fault in [
            Submit(0),
            Record(1),
            Wait(0),
            Submit(1),
            Decode(0),
            Wait(1),
            Decode(1),
        ] {
            let device = Device::default();
            device.fail.set(Some(fault));
            let err = device.run(WAVES).unwrap_err();
            assert_eq!(err.to_string(), format!("injected {fault:?}"));
            assert_eq!(device.log.borrow().last(), Some(&Drain));
            assert_eq!(device.pending.get(), None);
            device.run(WAVES).unwrap();
            assert_eq!(device.pending.get(), None);
        }
    }

    #[test]
    fn no_drain_before_submit_or_after_the_last_fence() {
        for fault in [Record(0), Decode(0)] {
            let device = Device::default();
            device.fail.set(Some(fault));
            assert!(device.run(&WAVES[..1]).is_err());
            assert!(!device.log.borrow().contains(&Drain));
            device.run(WAVES).unwrap();
        }
    }

    #[test]
    fn failed_drain_prevents_even_the_next_recording() {
        let device = Device::default();
        device.fail.set(Some(Decode(0)));
        device.fail_drain.set(true);
        assert!(device.run(WAVES).is_err());
        device.log.borrow_mut().clear();
        assert!(device.run(WAVES).is_err());
        assert!(device.log.borrow().is_empty());
    }

    #[test]
    fn unwind_also_drains_outstanding_work() {
        let device = Device::default();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _pending = Submission::start(&device, 0).unwrap();
            panic!("injected");
        }));
        assert!(result.is_err());
        assert_eq!(*device.log.borrow(), [Submit(0), Drain]);
        assert_eq!(device.pending.get(), None);
    }
}
