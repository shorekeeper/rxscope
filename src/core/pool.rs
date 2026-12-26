//! Fork and join over a fixed set of worker threads.
//! A call publishes a batch of indexed jobs. The workers and the calling thread claim indices until none is left, and the call returns once every claimed index has finished, so a job may borrow from the stack of the caller.
//! The caller takes part: The caller is a thread that would otherwise sleep until the batch is done. It first runs a piece of work of its own, which is how something that must stay on that thread proceeds beside the batch, and then claims indices like any worker. A batch therefore completes even if no worker ever wakes.
//! A batch is an allocation of its own: A worker that woke late may still hold a batch after the call that published it has returned. All it can then observe is that no index is left. Were the batch a slot reused by the next call, that worker could claim an index of the new batch and run it against the job of the old one.
//! What the borrow rests on: The job is a reference whose lifetime is erased so that threads which outlive the call can reach it. Three facts keep that sound. An index is handed out by one atomic increment, so each is claimed once. The job is only dereferenced after a claim that produced an index below the count. And `run` does not leave, by return or by unwinding, before the number of finished indices equals the count; a panic on any thread is caught, held and raised again on the calling thread after that point.
//! The pool is not reentrant: a job must not call back into the pool it runs on.

use std::any::Any;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

/// Job of one batch, called once per index from any thread of the pool.
type Job<'a> = dyn Fn(usize) + Sync + 'a;

/// Job reference with its lifetime erased, see the module note.
/// A raw pointer rather than a reference, because a late worker may hold the batch past the life of the pointee, and a pointer that is never dereferenced carries no validity requirement where a reference does.
struct JobPtr(*const Job<'static>);

// The pointee is `Sync`, so handing the pointer to several threads is the same as handing them the reference it was made from.
unsafe impl Send for JobPtr {}
unsafe impl Sync for JobPtr {}

/// Base of a slice whose elements are handed out one per index.
struct ItemPtr<T>(*mut T);

// Each index is claimed once, so no two threads receive the same element, and moving a `&mut T` to another thread is what `T: Send` permits.
unsafe impl<T: Send> Sync for ItemPtr<T> {}

impl<T> ItemPtr<T> {
    /// A method rather than a field access, so a closure captures the wrapper and its `Sync` implementation instead of the bare pointer inside it.
    fn at(&self, index: usize) -> *mut T {
        self.0.wrapping_add(index)
    }
}

struct Batch {
    job: JobPtr,
    count: usize,
    /// Next index to hand out. At or past the count nothing is left.
    next: AtomicUsize,
    /// Indices whose job has returned or panicked.
    done: Mutex<usize>,
    all_done: Condvar,
    /// First panic a job raised, rethrown on the calling thread after the join.
    panic: Mutex<Option<Box<dyn Any + Send>>>,
}

impl Batch {
    /// Claims and runs indices until none is left.
    fn work(&self) {
        loop {
            let index = self.next.fetch_add(1, Ordering::Relaxed);
            if index >= self.count {
                return;
            }
            // The claim above is what makes the pointee alive here: the caller is still inside `run`, waiting for this index among others.
            let job = unsafe { &*self.job.0 };
            if let Err(payload) = catch_unwind(AssertUnwindSafe(|| job(index))) {
                lock(&self.panic).get_or_insert(payload);
            }
            let mut done = lock(&self.done);
            *done += 1;
            if *done == self.count {
                self.all_done.notify_all();
            }
        }
    }

    fn wait(&self) {
        let mut done = lock(&self.done);
        while *done < self.count {
            done = self.all_done.wait(done).unwrap_or_else(|e| e.into_inner());
        }
    }
}

struct State {
    /// Batch on offer, absent between two calls.
    batch: Option<Arc<Batch>>,
    /// Raised by every publication, so a worker can tell a new batch from the one it has already drained.
    generation: u64,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

/// A poisoned lock only says that a job panicked, which is reported through the batch; the counters behind it stay consistent.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Pool {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

impl Pool {
    /// Builds a pool of `threads` threads, the calling one included, so one or nought starts no worker and every batch runs in place.
    /// A worker that cannot be started is reported and done without: the pool is then smaller than asked for, which `threads` states.
    pub fn new(threads: usize) -> Pool {
        let shared = Arc::new(Shared {
            state: Mutex::new(State { batch: None, generation: 0, shutdown: false }),
            wake: Condvar::new(),
        });
        let mut workers = Vec::with_capacity(threads.saturating_sub(1));
        for index in 1..threads.max(1) {
            let handle = shared.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("rxscope-worker-{}", index))
                .spawn(move || worker(handle));
            match spawned {
                Ok(joined) => workers.push(joined),
                Err(e) => {
                    crate::log_warn!("pool", "cannot start worker {}: {}", index, e);
                    break;
                }
            }
        }
        Pool { shared, workers }
    }

    /// Threads a batch is spread over, the calling one included.
    pub fn threads(&self) -> usize {
        self.workers.len() + 1
    }

    /// Runs `job` once for every index below `count` and `local` once on the calling thread, and returns what `local` returned after all of them.
    /// `local` runs first on the calling thread while the workers take indices; the calling thread then takes whatever is left.
    pub fn run<R>(&self, count: usize, job: &Job<'_>, local: impl FnOnce() -> R) -> R {
        if count == 0 || self.workers.is_empty() {
            let out = local();
            (0..count).for_each(job);
            return out;
        }

        let erased = unsafe { std::mem::transmute::<&Job<'_>, &'static Job<'static>>(job) };
        let batch = Arc::new(Batch {
            job: JobPtr(erased as *const Job<'static>),
            count,
            next: AtomicUsize::new(0),
            done: Mutex::new(0),
            all_done: Condvar::new(),
            panic: Mutex::new(None),
        });
        {
            let mut state = lock(&self.shared.state);
            state.batch = Some(batch.clone());
            state.generation = state.generation.wrapping_add(1);
        }
        // One wakeup per index at most. A worker that is not woken is not missed: the calling thread drains whatever nobody claimed.
        for _ in 0..count.min(self.workers.len()) {
            self.shared.wake.notify_one();
        }

        let out = catch_unwind(AssertUnwindSafe(local));
        batch.work();
        batch.wait();
        lock(&self.shared.state).batch = None;

        if let Some(payload) = lock(&batch.panic).take() {
            resume_unwind(payload);
        }
        match out {
            Ok(value) => value,
            Err(payload) => resume_unwind(payload),
        }
    }

    /// Calls `each` once per element, spread over the pool, while `local` runs on the calling thread. Returns what `local` returned after the join.
    pub fn for_each_mut<T: Send, R>(
        &self,
        items: &mut [T],
        each: impl Fn(&mut T) + Sync,
        local: impl FnOnce() -> R,
    ) -> R {
        let base = ItemPtr(items.as_mut_ptr());
        // `run` hands every index below the length to exactly one caller, so the references made here are in bounds and never overlap.
        let job = |index: usize| each(unsafe { &mut *base.at(index) });
        self.run(items.len(), &job, local)
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        lock(&self.shared.state).shutdown = true;
        self.shared.wake.notify_all();
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

fn worker(shared: Arc<Shared>) {
    let mut seen = 0u64;
    loop {
        let batch = {
            let mut state = lock(&shared.state);
            loop {
                if state.shutdown {
                    return;
                }
                if state.generation != seen {
                    seen = state.generation;
                    if let Some(batch) = state.batch.clone() {
                        break batch;
                    }
                }
                state = shared.wake.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };
        batch.work();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_item_is_visited_once_whatever_the_thread_count() {
        for threads in [0, 1, 2, 5] {
            let pool = Pool::new(threads);
            let mut items: Vec<u32> = (0..257).collect();
            for _ in 0..50 {
                let local = pool.for_each_mut(&mut items, |v| *v += 1, || 7);
                assert_eq!(local, 7);
            }
            assert!(items.iter().enumerate().all(|(i, &v)| v == i as u32 + 50));
        }
    }

    #[test]
    fn a_panic_in_a_job_reaches_the_caller_and_leaves_the_pool_usable() {
        let pool = Pool::new(3);
        let mut items: Vec<u32> = (0..16).collect();
        let failed = catch_unwind(AssertUnwindSafe(|| {
            pool.for_each_mut(&mut items, |v| assert!(*v != 5, "job failure under test"), || ())
        }));
        assert!(failed.is_err());

        let mut again = [1u32, 2, 3];
        pool.for_each_mut(&mut again, |v| *v *= 2, || ());
        assert_eq!(again, [2, 4, 6]);
    }
}