use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

/// Runs closures on background threads so slow subprocess calls don't freeze
/// the render loop; results drain in `App::tick` via [`Worker::poll`].
pub struct Worker<T: Send + 'static> {
    // Jobs send Some(result), or None when the job panicked, so `in_flight`
    // can never wedge and leave the UI stuck in a busy state.
    tx: Sender<Option<T>>,
    rx: Receiver<Option<T>>,
    in_flight: usize,
}

impl<T: Send + 'static> Worker<T> {
    #[must_use]
    pub fn new() -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            in_flight: 0,
        }
    }

    /// Spawn a job whose result is delivered to a later `poll()`.
    /// A panicking job is dropped silently but still clears the busy state.
    pub fn spawn<F: FnOnce() -> T + Send + 'static>(&mut self, job: F) {
        let tx = self.tx.clone();
        self.in_flight += 1;
        thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).ok();
            let _ = tx.send(result);
        });
    }

    /// Drain all completed results without blocking.
    pub fn poll(&mut self) -> Vec<T> {
        let mut out = Vec::new();
        while let Ok(v) = self.rx.try_recv() {
            self.in_flight = self.in_flight.saturating_sub(1);
            if let Some(v) = v {
                out.push(v);
            }
        }
        out
    }

    /// True while any job is still running.
    #[must_use]
    pub fn busy(&self) -> bool {
        self.in_flight > 0
    }
}

impl<T: Send + 'static> Default for Worker<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::Worker;
    use std::time::Duration;

    #[test]
    fn test_spawn_and_poll() {
        let mut worker: Worker<u32> = Worker::new();
        assert!(!worker.busy());
        worker.spawn(|| 42);
        assert!(worker.busy());

        let mut results = Vec::new();
        for _ in 0..100 {
            results.extend(worker.poll());
            if !results.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(results, vec![42]);
        assert!(!worker.busy());
    }
}
