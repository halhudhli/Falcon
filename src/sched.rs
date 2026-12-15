//! Fixed worker pools — the old build spawned a thread per task and
//! choked on catalogues/posters. Two pools, created once: network (6)
//! and image decode (3). No spawn-per-item anywhere else.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

type Job = Box<dyn FnOnce() + Send + 'static>;

#[derive(Clone)]
pub struct Pool {
    tx: Sender<Job>,
}

impl Pool {
    pub fn new(name: &'static str, workers: usize) -> Pool {
        let (tx, rx) = channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for i in 0..workers {
            let rx: Arc<Mutex<Receiver<Job>>> = Arc::clone(&rx);
            std::thread::Builder::new()
                .name(format!("falcon-{name}-{i}"))
                .spawn(move || loop {
                    let job = {
                        let guard = rx.lock().unwrap_or_else(|e| e.into_inner());
                        guard.recv()
                    };
                    match job {
                        Ok(job) => job(),
                        Err(_) => return,
                    }
                })
                .expect("worker thread");
        }
        Pool { tx }
    }

    pub fn submit<F: FnOnce() + Send + 'static>(&self, job: F) {
        let _ = self.tx.send(Box::new(job));
    }
}

#[derive(Clone)]
pub struct Pools {
    pub net: Pool,
    pub img: Pool,
}

impl Pools {
    pub fn new() -> Pools {
        Pools {
            net: Pool::new("net", 6),
            img: Pool::new("img", 3),
        }
    }
}

/// Bounded parallel map: at most `cap` concurrent executions, results in
/// input order. Used for addon fan-out (manifests/catalogs/streams) so a
/// 17-addon account never becomes 60 simultaneous requests.
pub fn parallel_map<T, R, F>(items: Vec<T>, cap: usize, f: F) -> Vec<R>
where
    T: Send,
    R: Send,
    F: Fn(T) -> R + Sync,
{
    use std::sync::atomic::{AtomicUsize, Ordering};
    let cap = cap.max(1);
    let next = AtomicUsize::new(0);
    let items: Vec<Option<T>> = items.into_iter().map(Some).collect();
    let items = Mutex::new(items);
    let results: Mutex<Vec<Option<R>>> = Mutex::new(Vec::new());
    {
        let mut r = results.lock().unwrap_or_else(|e| e.into_inner());
        let n = items.lock().unwrap_or_else(|e| e.into_inner()).len();
        r.resize_with(n, || None);
    }
    std::thread::scope(|scope| {
        for _ in 0..cap {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let item = {
                    let mut guard = items.lock().unwrap_or_else(|e| e.into_inner());
                    if i >= guard.len() {
                        return;
                    }
                    guard[i].take()
                };
                let Some(item) = item else { continue };
                let out = f(item);
                let mut guard = results.lock().unwrap_or_else(|e| e.into_inner());
                guard[i] = Some(out);
            });
        }
    });
    results
        .into_inner()
        .unwrap_or_else(|e| e.into_inner())
        .into_iter()
        .map(|r| r.expect("parallel_map result"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_map_keeps_order() {
        let out = parallel_map((0..20).collect::<Vec<_>>(), 4, |x| x * 2);
        assert_eq!(out, (0..20).map(|x| x * 2).collect::<Vec<_>>());
    }
}
