//! Single-queue dual-slot pipelining (up to 2 in-flight submissions).
//! Each slot owns separate metadata, indirect dispatch commands, copy command
//! buffer, and host readback storage. A failed submit/wait/decode can leave
//! unsignalled fences, so recovery drains the whole queue before any reuse.
use anyhow::Result;

pub(super) trait Queue {
    fn ensure_usable(&self) -> Result<()>;
    fn submit_slot(&self, slot: usize) -> Result<()>;
    fn wait_slot(&self, slot: usize) -> Result<()>;
    /// On failure the device must reject further requests.
    fn drain_or_disable(&self);
}

/// Own the wait obligation for up to 2 in-flight slots from *before*
/// submitting until their fences are waited on.
struct InFlight<'a, Q: Queue> {
    queue: &'a Q,
    slots: [Option<usize>; 2],
    len: usize,
}

impl<'a, Q: Queue> InFlight<'a, Q> {
    fn new(queue: &'a Q) -> Self {
        Self {
            queue,
            slots: [None, None],
            len: 0,
        }
    }

    fn push_and_submit(&mut self, slot: usize) -> Result<()> {
        debug_assert!(self.len < 2);
        self.slots[self.len] = Some(slot);
        self.len += 1;
        self.queue.submit_slot(slot)
    }

    fn wait_oldest(&mut self) -> Result<usize> {
        debug_assert!(self.len > 0);
        let slot = self.slots[0].unwrap();
        self.queue.wait_slot(slot)?;
        self.slots[0] = self.slots[1];
        self.slots[1] = None;
        self.len -= 1;
        Ok(slot)
    }
}

impl<Q: Queue> Drop for InFlight<'_, Q> {
    fn drop(&mut self) {
        if self.len > 0 {
            self.queue.drain_or_disable();
        }
    }
}

/// Own a single submission's wait obligation (used by one-shot weight uploads).
pub(super) struct Submission<'a, Q: Queue> {
    queue: &'a Q,
    pending: bool,
}

impl<'a, Q: Queue> Submission<'a, Q> {
    pub(super) fn armed(queue: &'a Q) -> Self {
        Self {
            queue,
            pending: true,
        }
    }

    pub(super) fn wait(mut self, slot: usize) -> Result<()> {
        self.queue.wait_slot(slot)?;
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

/// Execute waves with 2-in-flight single-queue pipelining:
/// `Record(0), Submit(0), Record(1), Submit(1), Wait(0), Decode(0), Record(0), Submit(0), ...`
/// while preserving single-wave latency (`Record(0), Submit(0), Wait(0), Decode(0)`).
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

    let mut inflight = InFlight::new(queue);
    let mut metas: [Option<(&[usize], M)>; 2] = [None, None];

    metas[0] = Some((first, record(encoder, 0, first)?));
    inflight.push_and_submit(0)?;

    let mut next_slot = 1usize;
    for &next_wave in rest {
        metas[next_slot] = Some((next_wave, record(encoder, next_slot, next_wave)?));
        inflight.push_and_submit(next_slot)?;
        let done_slot = inflight.wait_oldest()?;
        let (done_wave, done_meta) = metas[done_slot].take().unwrap();
        decode(encoder, done_slot, done_wave, &done_meta)?;
        next_slot = done_slot;
    }

    while inflight.len > 0 {
        let done_slot = inflight.wait_oldest()?;
        let (done_wave, done_meta) = metas[done_slot].take().unwrap();
        decode(encoder, done_slot, done_wave, &done_meta)?;
    }
    Ok(())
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
        pending: RefCell<Vec<usize>>,
        max_in_flight: Cell<usize>,
        fail: Cell<Option<Step>>,
        fail_after_count: Cell<usize>,
        fail_drain: Cell<bool>,
        disabled: Cell<bool>,
        log: RefCell<Vec<Step>>,
    }

    impl Device {
        fn step(&self, step: Step) -> Result<()> {
            self.log.borrow_mut().push(step);
            if self.fail.get() == Some(step) {
                let left = self.fail_after_count.get();
                if left == 0 {
                    self.fail.set(None);
                    bail!("injected {step:?}");
                }
                self.fail_after_count.set(left - 1);
            }
            Ok(())
        }

        fn run(&self, waves: &[&[usize]]) -> Result<()> {
            execute(
                self,
                &mut (),
                waves,
                |_, slot, rows| {
                    assert!(!self.pending.borrow().contains(&slot));
                    self.step(Record(slot))?;
                    Ok(rows[0])
                },
                |_, slot, rows, &recorded| {
                    assert!(!self.pending.borrow().contains(&slot));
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
            {
                let mut p = self.pending.borrow_mut();
                assert!(!p.contains(&slot));
                assert!(p.len() < 2);
                p.push(slot);
                self.max_in_flight
                    .set(self.max_in_flight.get().max(p.len()));
            }
            self.step(Submit(slot))
        }

        fn wait_slot(&self, slot: usize) -> Result<()> {
            {
                let p = self.pending.borrow();
                assert_eq!(p.first().copied(), Some(slot));
            }
            self.step(Wait(slot))?;
            self.pending.borrow_mut().remove(0);
            Ok(())
        }

        fn drain_or_disable(&self) {
            self.log.borrow_mut().push(Drain);
            if self.fail_drain.get() {
                self.disabled.set(true);
            } else {
                self.pending.borrow_mut().clear();
            }
        }
    }

    const WAVES: &[&[usize]] = &[&[0, 2], &[3], &[4, 7]];

    #[test]
    fn overlap_host_work_with_two_in_flight_submissions() {
        let device = Device::default();
        device.run(&[]).unwrap();
        device.run(WAVES).unwrap();
        assert_eq!(device.max_in_flight.get(), 2);
        assert_eq!(
            *device.log.borrow(),
            [
                Record(0),
                Submit(0),
                Record(1),
                Submit(1),
                Wait(0),
                Decode(0),
                Record(0),
                Submit(0),
                Wait(1),
                Decode(1),
                Wait(0),
                Decode(0),
            ]
        );
        assert!(device.pending.borrow().is_empty());
    }

    #[test]
    fn single_wave_keeps_minimal_submit_wait_decode_sequence() {
        let device = Device::default();
        device.run(&WAVES[..1]).unwrap();
        assert_eq!(device.max_in_flight.get(), 1);
        assert_eq!(
            *device.log.borrow(),
            [Record(0), Submit(0), Wait(0), Decode(0)]
        );
        assert!(device.pending.borrow().is_empty());
    }

    #[test]
    fn interrupted_waves_drain_before_retry_and_preserve_the_error() {
        for (fault, skip) in [
            (Submit(0), 0),
            (Record(1), 0),
            (Submit(1), 0),
            (Wait(0), 0),
            (Decode(0), 0),
            (Record(0), 1),
            (Submit(0), 1),
            (Wait(1), 0),
            (Decode(1), 0),
            (Wait(0), 1),
        ] {
            let device = Device::default();
            device.fail.set(Some(fault));
            device.fail_after_count.set(skip);
            let err = device.run(WAVES).unwrap_err();
            assert_eq!(err.to_string(), format!("injected {fault:?}"));
            assert_eq!(device.log.borrow().last(), Some(&Drain));
            assert!(device.pending.borrow().is_empty());
            device.run(WAVES).unwrap();
            assert!(device.pending.borrow().is_empty());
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
        // Final Decode(0) of a 3-wave run also happens after the last fence.
        let device = Device::default();
        device.fail.set(Some(Decode(0)));
        device.fail_after_count.set(1);
        assert!(device.run(WAVES).is_err());
        assert!(!device.log.borrow().contains(&Drain));
        device.run(WAVES).unwrap();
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
    fn unwind_also_drains_two_in_flight_submissions() {
        let device = Device::default();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut inflight = InFlight::new(&device);
            inflight.push_and_submit(0).unwrap();
            inflight.push_and_submit(1).unwrap();
            panic!("injected");
        }));
        assert!(result.is_err());
        assert_eq!(*device.log.borrow(), [Submit(0), Submit(1), Drain]);
        assert!(device.pending.borrow().is_empty());
    }
}
