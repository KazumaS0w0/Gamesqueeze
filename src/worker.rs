use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
};

type Task = Box<dyn FnOnce(&mut Option<rusqlite::Connection>) + Send + 'static>;

/// Single dedicated background worker owning one SQLite connection and executing
/// tasks serially so UI callbacks stay responsive and DB writes never contend.
pub struct Worker {
    tx: Option<Sender<Task>>,
    handle: Option<JoinHandle<()>>,
    analysis_cancel: Arc<AtomicBool>,
}

impl Worker {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel::<Task>();
        let handle = thread::spawn(move || {
            // Lazy-open SQLite only when the first task executes so --tray stays idle.
            let mut db: Option<rusqlite::Connection> = None;
            while let Ok(task) = rx.recv() {
                if db.is_none() {
                    db = crate::store::connect().ok();
                }
                task(&mut db);
            }
        });
        Self {
            tx: Some(tx),
            handle: Some(handle),
            analysis_cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        self.analysis_cancel.clone()
    }

    pub fn cancel_idle_analysis(&self) {
        self.analysis_cancel.store(true, Ordering::Release);
    }

    pub fn send(&self, task: impl FnOnce(&mut Option<rusqlite::Connection>) + Send + 'static) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Box::new(task));
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel_idle_analysis();
        self.tx.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn b03_worker() {
        let worker = Worker::spawn();
        let barrier = Arc::new(Barrier::new(2));
        let b2 = barrier.clone();
        let finished = Arc::new(AtomicBool::new(false));
        let f2 = finished.clone();
        worker.send(move |_| {
            b2.wait();
            f2.store(true, Ordering::Release);
        });
        // Caller stays responsive while worker blocks at barrier
        assert!(!finished.load(Ordering::Acquire));
        barrier.wait();
        drop(worker);
        assert!(finished.load(Ordering::Acquire));
    }
}
