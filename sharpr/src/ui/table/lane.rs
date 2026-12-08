//! The board's own capped decode lane (canvas-design.md §7.2).
//!
//! A few threads at nice 10 serve one priority queue that the board
//! replaces whenever what it wants changes, so cards scrolled past are never
//! decoded. Before every decode a worker asks the busy probe (the
//! filmstrip's `ThumbnailWorker::visible_busy_probe()` in the app) and gives
//! way while visible filmstrip thumbnails are waiting. Dropping the lane
//! stops its threads; results from a retired generation are discarded.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};

use super::decode::{self, Pixels};
use crate::table::board::CardId;
use crate::table::lod::Tier;

/// Whether higher-priority work (visible filmstrip thumbnails) is waiting.
pub type BusyProbe = Arc<dyn Fn() -> bool + Send + Sync>;

/// Makes a job's pixels: the real decoder, or a stub in tests.
pub type Decode = Arc<dyn Fn(&Job, &dyn Fn() -> bool) -> Result<Pixels, String> + Send + Sync>;

/// How long a worker waits before asking the busy probe again.
const YIELD_WAIT: Duration = Duration::from_millis(4);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub card: CardId,
    pub tier: Tier,
    pub path: PathBuf,
    pub needs_size: bool,
}

pub struct Done {
    pub card: CardId,
    pub tier: Tier,
    pub pixels: Result<Pixels, String>,
    pub decode_ms: f64,
    pub path: PathBuf,
    pub stamp: Option<(u64, i64)>,
    pub original_size: Option<(u32, u32)>,
}

#[derive(Default)]
struct Queue {
    /// Waiting jobs, most wanted first.
    jobs: Vec<Job>,
    running: HashSet<(CardId, Tier)>,
    shutdown: bool,
    yields: u64,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    generation: AtomicU64,
    busy: Option<BusyProbe>,
}

pub struct Lane {
    shared: Arc<Shared>,
    results: Receiver<Done>,
}

impl Lane {
    /// Starts `threads` workers. `decode` makes a tier's pixels (the real
    /// decoder in the app, a stub in tests).
    pub fn spawn(threads: usize, busy: Option<BusyProbe>, gpu_limit: u32) -> Lane {
        Self::spawn_with(
            threads,
            busy,
            Arc::new(move |job, cancelled| decode::tier(&job.path, job.tier, gpu_limit, cancelled)),
        )
    }

    pub fn spawn_with(threads: usize, busy: Option<BusyProbe>, decode: Decode) -> Lane {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            wake: Condvar::new(),
            generation: AtomicU64::new(0),
            busy,
        });
        // Bounded, so finished pixels wait in the workers rather than pile
        // up when the main loop is slow to take them.
        let (tx, results) = async_channel::bounded(16);
        for i in 0..threads.max(1) {
            let shared = shared.clone();
            let tx = tx.clone();
            let decode = decode.clone();
            let _ = std::thread::Builder::new()
                .name(format!("table-lane-{i}"))
                .spawn(move || work(&shared, &tx, &decode));
        }
        Lane { shared, results }
    }

    pub fn results(&self) -> Receiver<Done> {
        self.results.clone()
    }

    /// Replaces the waiting jobs with `jobs` (most wanted first). Jobs
    /// already being decoded are not repeated.
    pub fn want(&self, jobs: Vec<Job>) {
        let Ok(mut queue) = self.shared.queue.lock() else {
            return;
        };
        let running = &queue.running;
        let jobs: Vec<Job> = jobs
            .into_iter()
            .filter(|job| !running.contains(&(job.card, job.tier)))
            .collect();
        if queue.jobs == jobs {
            return;
        }
        queue.jobs = jobs;
        drop(queue);
        self.shared.wake.notify_all();
    }

    pub fn finished(&self, card: CardId, tier: Tier) {
        if let Ok(mut queue) = self.shared.queue.lock() {
            queue.running.remove(&(card, tier));
        }
    }

    #[cfg(test)]
    pub fn waiting(&self) -> usize {
        self.shared.queue.lock().map_or(0, |q| q.jobs.len())
    }

    /// How many times a worker gave way to the busy probe.
    #[cfg(test)]
    pub fn yields(&self) -> u64 {
        self.shared.queue.lock().map_or(0, |q| q.yields)
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        self.shared.generation.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut queue) = self.shared.queue.lock() {
            queue.jobs.clear();
            queue.shutdown = true;
        }
        self.shared.wake.notify_all();
        self.results.close();
    }
}

fn work(shared: &Shared, tx: &Sender<Done>, decode: &Decode) {
    lower_priority();
    loop {
        let (job, generation) = {
            let Ok(mut queue) = shared.queue.lock() else {
                return;
            };
            loop {
                if queue.shutdown {
                    return;
                }
                if !queue.jobs.is_empty() {
                    if shared.busy.as_ref().is_some_and(|busy| busy()) {
                        queue.yields += 1;
                        queue = match shared.wake.wait_timeout(queue, YIELD_WAIT) {
                            Ok((queue, _)) => queue,
                            Err(_) => return,
                        };
                        continue;
                    }
                    break;
                }
                queue = match shared.wake.wait(queue) {
                    Ok(queue) => queue,
                    Err(_) => return,
                };
            }
            let job = queue.jobs.remove(0);
            queue.running.insert((job.card, job.tier));
            (job, shared.generation.load(Ordering::Relaxed))
        };
        let started = Instant::now();
        let stamp = file_stamp(&job.path);
        let pixels = decode(&job, &|| {
            generation != shared.generation.load(Ordering::Relaxed)
        });
        let original_size = (pixels.is_ok() && job.needs_size)
            .then(|| crate::export::oriented_source_dimensions(&job.path).ok())
            .flatten();
        let decode_ms = started.elapsed().as_secs_f64() * 1000.0;
        if generation != shared.generation.load(Ordering::Relaxed) {
            continue;
        }
        let done = Done {
            card: job.card,
            tier: job.tier,
            pixels,
            decode_ms,
            path: job.path,
            stamp,
            original_size,
        };
        if tx.send_blocking(done).is_err() {
            return;
        }
    }
}

pub(super) fn file_stamp(path: &std::path::Path) -> Option<(u64, i64)> {
    std::fs::metadata(path)
        .ok()
        .filter(|meta| meta.is_file())
        .map(|meta| crate::fingerprint::file_stamp(&meta))
}

/// Nice 10: below the GTK main thread and the filmstrip's workers.
pub(super) fn lower_priority() {
    // SAFETY: a plain syscall on the calling thread's own id.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 10);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn stub() -> Decode {
        Arc::new(|job: &Job, _| {
            Ok(Pixels {
                width: job.card,
                height: 1,
                bgra: Vec::new(),
            })
        })
    }

    fn job(card: CardId) -> Job {
        Job {
            card,
            tier: Tier::Mid,
            path: PathBuf::from("/nonexistent"),
            needs_size: false,
        }
    }

    #[test]
    fn the_lane_waits_while_the_filmstrip_is_busy_then_decodes_in_order() {
        let busy = Arc::new(AtomicBool::new(true));
        let probe = {
            let busy = busy.clone();
            Arc::new(move || busy.load(Ordering::Relaxed)) as BusyProbe
        };
        let lane = Lane::spawn_with(1, Some(probe), stub());
        lane.want(vec![job(1), job(2), job(3)]);
        std::thread::sleep(Duration::from_millis(40));
        assert!(lane.results().try_recv().is_err(), "decoded while busy");
        assert!(lane.yields() > 0);
        // What the board wants changes while it waits: card 1 scrolled away.
        lane.want(vec![job(3), job(2)]);
        busy.store(false, Ordering::Relaxed);
        let rx = lane.results();
        let order: Vec<CardId> = (0..2).map(|_| rx.recv_blocking().unwrap().card).collect();
        assert_eq!(order, vec![3, 2]);
        assert_eq!(lane.waiting(), 0);
    }

    #[test]
    fn dropping_the_lane_stops_the_workers() {
        let lane = Lane::spawn_with(2, None, stub());
        let rx = lane.results();
        lane.want(vec![job(7)]);
        let done = rx.recv_blocking().unwrap();
        assert_eq!(done.card, 7);
        drop(lane);
        assert!(rx.recv_blocking().is_err());
    }
}
