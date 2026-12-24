//! Workspace-wide FIFO resource leases. A lease covers the entire Rayon pool;
//! no job creates workers before its requested capacity has been reserved.
use crate::{Result, invalid};
use std::{
    collections::VecDeque,
    sync::{Condvar, Mutex},
    time::Duration,
};

#[derive(Debug, Default)]
struct State {
    active: u32,
    next: u64,
    waiting: VecDeque<(u64, u32)>,
}
#[derive(Debug)]
pub struct WorkerBudget {
    capacity: u32,
    state: Mutex<State>,
    changed: Condvar,
}
#[derive(Debug)]
pub struct WorkerLease<'a> {
    budget: &'a WorkerBudget,
    slots: u32,
}
impl WorkerBudget {
    pub fn new(capacity: u32) -> Result<Self> {
        if capacity == 0 {
            return Err(invalid("worker budget must be positive"));
        }
        Ok(Self {
            capacity,
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
        })
    }
    pub fn capacity(&self) -> u32 {
        self.capacity
    }
    /// Immediate admission for interactive operations. Never queues or bypasses
    /// an existing FIFO waiter; None proves this call acquired no worker slots.
    pub fn try_acquire(&self, slots: u32) -> Result<Option<WorkerLease<'_>>> {
        if slots == 0 || slots > self.capacity {
            return Err(invalid("worker slots exceed workspace capacity"));
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| invalid("worker scheduler poisoned"))?;
        if !state.waiting.is_empty() || slots > self.capacity - state.active {
            return Ok(None);
        }
        state.active += slots;
        Ok(Some(WorkerLease {
            budget: self,
            slots,
        }))
    }
    /// Cancellation is polled while queued. Strict FIFO prevents a stream of
    /// small jobs from starving a larger request; unused capacity may wait.
    pub fn acquire(
        &self,
        slots: u32,
        stopped: impl Fn() -> bool,
    ) -> Result<Option<WorkerLease<'_>>> {
        if slots == 0 || slots > self.capacity {
            return Err(invalid("worker slots exceed workspace capacity"));
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| invalid("worker scheduler poisoned"))?;
        let ticket = state.next;
        state.next = ticket
            .checked_add(1)
            .ok_or_else(|| invalid("scheduler ticket exhausted"))?;
        state.waiting.push_back((ticket, slots));
        loop {
            if stopped() {
                state.waiting.retain(|(id, _)| *id != ticket);
                self.changed.notify_all();
                return Ok(None);
            }
            if state.waiting.front().is_some_and(|(id, _)| *id == ticket)
                && slots <= self.capacity - state.active
            {
                state.waiting.pop_front();
                state.active += slots;
                return Ok(Some(WorkerLease {
                    budget: self,
                    slots,
                }));
            }
            state = self
                .changed
                .wait_timeout(state, Duration::from_millis(25))
                .map_err(|_| invalid("worker scheduler poisoned"))?
                .0;
        }
    }
}
impl Drop for WorkerLease<'_> {
    fn drop(&mut self) {
        // Release even if a panicking worker poisoned another application lock.
        let mut state = self
            .budget
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.active -= self.slots;
        self.budget.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU32, Ordering},
            mpsc,
        },
        thread,
        time::Instant,
    };

    fn queued(budget: &WorkerBudget, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if budget.state.lock().expect("state").waiting.len() == count {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "queue did not reach {count} waiters"
            );
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn cancelled_fifo_head_releases_unused_capacity_for_next_waiter() {
        let budget = Arc::new(WorkerBudget::new(3).expect("budget"));
        let held = budget.acquire(2, || false).expect("lease").expect("active");
        let cancelled = Arc::new(AtomicBool::new(false));
        let large_budget = Arc::clone(&budget);
        let stop = Arc::clone(&cancelled);
        let large = thread::spawn(move || {
            assert!(
                large_budget
                    .acquire(2, || stop.load(Ordering::Acquire))
                    .expect("queued")
                    .is_none()
            );
        });
        queued(&budget, 1);
        let small_budget = Arc::clone(&budget);
        let (acquired, received) = mpsc::sync_channel(1);
        let small = thread::spawn(move || {
            let lease = small_budget
                .acquire(1, || false)
                .expect("small")
                .expect("lease");
            acquired.send(()).expect("notify");
            drop(lease);
        });
        queued(&budget, 2);
        assert_eq!(budget.state.lock().expect("state").active, 2);
        assert!(
            received.try_recv().is_err(),
            "small request bypassed FIFO head"
        );
        cancelled.store(true, Ordering::Release);
        received
            .recv_timeout(Duration::from_secs(5))
            .expect("small admitted after head cancelled");
        large.join().expect("large thread");
        small.join().expect("small thread");
        drop(held);
        assert_eq!(budget.state.lock().expect("state").active, 0);
    }

    #[test]
    fn immediate_admission_never_queues_or_exceeds_capacity() {
        let budget = WorkerBudget::new(2).expect("budget");
        assert!(budget.try_acquire(0).is_err());
        assert!(budget.try_acquire(3).is_err());
        let first = budget.try_acquire(2).expect("try").expect("admitted");
        assert!(budget.try_acquire(1).expect("busy").is_none());
        let state = budget.state.lock().expect("state");
        assert_eq!(state.active, 2);
        assert_eq!(state.next, 0);
        assert!(state.waiting.is_empty());
        drop(state);
        drop(first);
        assert!(budget.try_acquire(2).expect("retry").is_some());
    }
    #[test]
    fn immediate_admission_cannot_starve_a_larger_fifo_waiter() {
        let budget = Arc::new(WorkerBudget::new(3).expect("budget"));
        let held = budget.acquire(2, || false).expect("lease").expect("active");
        let queued_budget = Arc::clone(&budget);
        let (send, receive) = mpsc::sync_channel(1);
        let waiter = thread::spawn(move || {
            let lease = queued_budget
                .acquire(2, || false)
                .expect("wait")
                .expect("admitted");
            send.send(()).expect("notify");
            drop(lease);
        });
        queued(&budget, 1);
        for _ in 0..100 {
            assert!(budget.try_acquire(1).expect("respect FIFO").is_none());
        }
        assert_eq!(budget.state.lock().expect("state").waiting.len(), 1);
        drop(held);
        receive
            .recv_timeout(Duration::from_secs(5))
            .expect("waiter advances");
        waiter.join().expect("waiter");
        assert!(budget.try_acquire(3).expect("all released").is_some());
    }

    #[test]
    fn simultaneous_job_leases_never_exceed_workspace_budget() {
        let budget = Arc::new(WorkerBudget::new(4).expect("budget"));
        let active = Arc::new(AtomicU32::new(0));
        let maximum = Arc::new(AtomicU32::new(0));
        thread::scope(|scope| {
            for slots in [1, 2, 3, 4, 2, 1, 3, 1] {
                let (budget, active, maximum) = (
                    Arc::clone(&budget),
                    Arc::clone(&active),
                    Arc::clone(&maximum),
                );
                scope.spawn(move || {
                    for _ in 0..10 {
                        let lease = budget
                            .acquire(slots, || false)
                            .expect("lease")
                            .expect("admitted");
                        let current = active.fetch_add(slots, Ordering::SeqCst) + slots;
                        maximum.fetch_max(current, Ordering::SeqCst);
                        assert!(current <= budget.capacity());
                        thread::yield_now();
                        active.fetch_sub(slots, Ordering::SeqCst);
                        drop(lease);
                    }
                });
            }
        });
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(maximum.load(Ordering::SeqCst), 4);
        assert!(budget.acquire(0, || false).is_err());
        assert!(budget.acquire(5, || false).is_err());
        assert!(
            budget
                .acquire(1, || true)
                .expect("cancel before admission")
                .is_none()
        );
    }
}
