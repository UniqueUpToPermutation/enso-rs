//! [`WorkPool`]: the thread pool that runs workstreams' Work phases
//! (design §3a, decision 33).

use std::sync::Arc;

/// A thread pool for the **Work** phase of phased workstreams. One is
/// usually shared by every workstream of an engine
/// ([`Workstream::use_pool`](crate::Workstream::use_pool)): each step,
/// the workstream's own thread runs Begin, hands the Work blocks to the
/// pool (each as soon as the Work blocks it reads from have run), waits
/// for them, then runs End.
///
/// Built on rayon (a work-stealing pool), with a pool of its own, never
/// rayon's global one. Cheap to clone (shared).
#[derive(Clone)]
pub struct WorkPool(pub(crate) Arc<rayon::ThreadPool>);

impl WorkPool {
    /// A pool of `threads` threads (at least 1), named `enso:work#N`.
    pub fn new(threads: usize) -> Result<Self, String> {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads.max(1))
            .thread_name(|i| format!("enso:work#{i}"))
            .build()
            .map(|pool| Self(Arc::new(pool)))
            .map_err(|err| format!("can't start the work pool: {err}"))
    }

    /// The default size: one thread per core, less one for the
    /// workstream threads waiting on it (at least 1).
    pub fn default_threads() -> usize {
        std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1).max(1))
    }

    /// How many threads it has.
    pub fn threads(&self) -> usize {
        self.0.current_num_threads()
    }
}

impl std::fmt::Debug for WorkPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkPool").field("threads", &self.threads()).finish()
    }
}
