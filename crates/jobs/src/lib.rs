//! Job system para trabajo largo (generación, mallado) con prioridad y cancelación sobre rayon.
//!
//! - [`JobSystem`]: pool propio (`rayon::ThreadPool`) más una cola por prioridad.
//!   Cada `spawn` encola el trabajo y lanza una tarea al pool que saca **el trabajo de mayor
//!   prioridad pendiente** (FIFO dentro de la misma prioridad), así que el orden lo decide la
//!   cola y no el orden de llegada al pool.
//! - [`CancelToken`]: cancelación cooperativa. Un job cancelado antes de empezar no se ejecuta;
//!   uno en curso debe consultar [`CancelToken::is_cancelled`].
//! - [`JobHandle`]: resultado del job. Soltar un handle sin tomar el resultado cancela el job.
//! - Un panic dentro del job se captura y llega como [`JobError::Panicked`]; el pool sigue vivo.

use std::any::Any;
use std::cmp::Ordering as CmpOrdering;
use std::collections::BinaryHeap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use thiserror::Error;

/// Errores del job system.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum JobError {
    /// No se pudo crear el pool de hilos.
    #[error("no se pudo crear el pool de hilos: {0}")]
    PoolBuild(String),
    /// El job hizo panic; el mensaje es el payload si era texto.
    #[error("el job hizo panic: {0}")]
    Panicked(String),
    /// El job se canceló antes de empezar y no se ejecutó.
    #[error("job cancelado antes de empezar")]
    Cancelled,
}

/// Prioridad de un job. Mayor prioridad sale antes de la cola.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum Priority {
    Low,
    #[default]
    Normal,
    High,
    Critical,
}

/// Token de cancelación cooperativa que recibe cada job.
#[derive(Debug, Clone)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    /// `true` si alguien pidió cancelar el job (vía [`JobHandle::cancel`] o soltando el handle).
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
}

/// Estado compartido entre el job y su handle.
struct Slot<T> {
    cancelled: Arc<AtomicBool>,
    finished: AtomicBool,
    result: Mutex<Option<Result<T, JobError>>>,
}

impl<T> Slot<T> {
    fn finish(&self, result: Result<T, JobError>) {
        *lock(&self.result) = Some(result);
        self.finished.store(true, Ordering::Release);
    }
}

/// Resultado de un job lanzado con [`JobSystem::spawn`].
///
/// Soltarlo sin haber tomado el resultado cancela el job.
pub struct JobHandle<T> {
    slot: Arc<Slot<T>>,
    taken: bool,
}

impl<T> JobHandle<T> {
    /// Pide cancelar el job (cooperativo si ya está en curso).
    pub fn cancel(&self) {
        self.slot.cancelled.store(true, Ordering::Release);
    }

    /// `true` cuando el job terminó (con éxito, error, panic o cancelado antes de empezar).
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.slot.finished.load(Ordering::Acquire)
    }

    /// Toma el resultado si el job terminó. Devuelve `None` si aún no terminó o si el
    /// resultado ya se tomó.
    pub fn try_take(&mut self) -> Option<Result<T, JobError>> {
        if !self.is_finished() {
            return None;
        }
        let result = lock(&self.slot.result).take();
        if result.is_some() {
            self.taken = true;
        }
        result
    }
}

impl<T> Drop for JobHandle<T> {
    fn drop(&mut self) {
        if !self.taken {
            self.cancel();
        }
    }
}

impl<T> std::fmt::Debug for JobHandle<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobHandle")
            .field("finished", &self.is_finished())
            .field("taken", &self.taken)
            .finish_non_exhaustive()
    }
}

/// Trabajo encolado, ya tipo-borrado.
struct Entry {
    priority: Priority,
    seq: u64,
    run: Box<dyn FnOnce() + Send>,
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.priority == other.priority && self.seq == other.seq
    }
}

impl Eq for Entry {}

impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for Entry {
    /// Max-heap: mayor prioridad primero; a igual prioridad, menor `seq` (FIFO).
    fn cmp(&self, other: &Self) -> CmpOrdering {
        self.priority
            .cmp(&other.priority)
            .then_with(|| other.seq.cmp(&self.seq))
    }
}

struct Shared {
    queue: Mutex<BinaryHeap<Entry>>,
    running: AtomicUsize,
    next_seq: AtomicU64,
}

impl Shared {
    /// Saca y ejecuta el trabajo de mayor prioridad (si queda alguno).
    fn run_one(&self) {
        let entry = lock(&self.queue).pop();
        if let Some(entry) = entry {
            (entry.run)();
        }
    }
}

/// Pool de hilos con cola por prioridad y cancelación.
pub struct JobSystem {
    pool: rayon::ThreadPool,
    shared: Arc<Shared>,
}

impl JobSystem {
    /// Crea un pool con `threads` hilos (0 = uno por núcleo, como rayon).
    ///
    /// # Errors
    /// [`JobError::PoolBuild`] si rayon no puede crear los hilos.
    pub fn new(threads: usize) -> Result<Self, JobError> {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("omega-job-{i}"))
            .build()
            .map_err(|e| JobError::PoolBuild(e.to_string()))?;
        tracing::debug!(threads = pool.current_num_threads(), "job system creado");
        Ok(Self {
            pool,
            shared: Arc::new(Shared {
                queue: Mutex::new(BinaryHeap::new()),
                running: AtomicUsize::new(0),
                next_seq: AtomicU64::new(0),
            }),
        })
    }

    /// Número de hilos del pool.
    #[must_use]
    pub fn threads(&self) -> usize {
        self.pool.current_num_threads()
    }

    /// Encola un job con la prioridad dada.
    pub fn spawn<T, F>(&self, priority: Priority, job: F) -> JobHandle<T>
    where
        T: Send + 'static,
        F: FnOnce(&CancelToken) -> T + Send + 'static,
    {
        let cancelled = Arc::new(AtomicBool::new(false));
        let slot = Arc::new(Slot {
            cancelled: Arc::clone(&cancelled),
            finished: AtomicBool::new(false),
            result: Mutex::new(None),
        });
        let job_slot = Arc::clone(&slot);
        let shared = Arc::clone(&self.shared);
        let run = Box::new(move || {
            let token = CancelToken { flag: cancelled };
            if token.is_cancelled() {
                job_slot.finish(Err(JobError::Cancelled));
                return;
            }
            shared.running.fetch_add(1, Ordering::AcqRel);
            let outcome = catch_unwind(AssertUnwindSafe(|| job(&token)));
            shared.running.fetch_sub(1, Ordering::AcqRel);
            let result = outcome.map_err(|payload| {
                let msg = panic_message(payload.as_ref());
                tracing::warn!(%msg, "job con panic capturado");
                JobError::Panicked(msg)
            });
            job_slot.finish(result);
        });
        let seq = self.shared.next_seq.fetch_add(1, Ordering::Relaxed);
        lock(&self.shared.queue).push(Entry { priority, seq, run });
        let shared = Arc::clone(&self.shared);
        self.pool.spawn(move || shared.run_one());
        JobHandle { slot, taken: false }
    }

    /// Jobs en cola sin empezar (incluye cancelados aún no descartados).
    #[must_use]
    pub fn queued(&self) -> usize {
        lock(&self.shared.queue).len()
    }

    /// Jobs ejecutándose ahora mismo.
    #[must_use]
    pub fn running(&self) -> usize {
        self.shared.running.load(Ordering::Acquire)
    }
}

impl std::fmt::Debug for JobSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobSystem")
            .field("threads", &self.threads())
            .field("queued", &self.queued())
            .field("running", &self.running())
            .finish()
    }
}

/// Bloquea un mutex recuperando el dato si otro hilo lo envenenó (los jobs no dejan
/// invariantes a medias: el panic se captura fuera de las secciones críticas).
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        String::from("panic sin mensaje")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    const TIMEOUT: Duration = Duration::from_secs(10);

    /// Espera activa acotada (con yield) hasta que el handle termine.
    fn wait<T>(h: &JobHandle<T>) {
        let start = std::time::Instant::now();
        while !h.is_finished() {
            assert!(start.elapsed() < TIMEOUT, "job no terminó a tiempo");
            std::thread::yield_now();
        }
    }

    /// Lanza un job que bloquea el único hilo hasta que se envíe por `release`.
    /// Devuelve el handle cuando el job ya está en curso.
    fn block_worker(js: &JobSystem) -> (JobHandle<()>, mpsc::Sender<()>) {
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let h = js.spawn(Priority::Critical, move |_| {
            let _ = started_tx.send(());
            let _ = release_rx.recv_timeout(TIMEOUT);
        });
        started_rx
            .recv_timeout(TIMEOUT)
            .expect("bloqueador no arrancó");
        (h, release_tx)
    }

    #[test]
    fn priority_order_with_fifo_ties() {
        let js = JobSystem::new(1).expect("pool");
        let (blocker, release) = block_worker(&js);
        let order = Arc::new(Mutex::new(Vec::new()));
        let plan = [
            (Priority::Low, "low1"),
            (Priority::Normal, "normal1"),
            (Priority::Critical, "crit"),
            (Priority::Low, "low2"),
            (Priority::High, "high"),
            (Priority::Normal, "normal2"),
        ];
        let mut handles = Vec::new();
        for (p, name) in plan {
            let order = Arc::clone(&order);
            handles.push(js.spawn(p, move |_| order.lock().expect("lock").push(name)));
        }
        assert_eq!(js.queued(), plan.len());
        release.send(()).expect("release");
        wait(&blocker);
        for h in &handles {
            wait(h);
        }
        assert_eq!(
            *order.lock().expect("lock"),
            vec!["crit", "high", "normal1", "normal2", "low1", "low2"]
        );
    }

    #[test]
    fn cancel_before_start_never_runs() {
        let js = JobSystem::new(1).expect("pool");
        let (blocker, release) = block_worker(&js);
        let ran = Arc::new(AtomicBool::new(false));
        let ran2 = Arc::clone(&ran);
        let mut h = js.spawn(Priority::Normal, move |_| {
            ran2.store(true, Ordering::SeqCst);
        });
        h.cancel();
        // Un handle soltado también cancela.
        let ran3 = Arc::clone(&ran);
        drop(js.spawn(Priority::High, move |_| ran3.store(true, Ordering::SeqCst)));
        release.send(()).expect("release");
        wait(&blocker);
        wait(&h);
        assert_eq!(h.try_take(), Some(Err(JobError::Cancelled)));
        // Un último job tras los cancelados garantiza que la cola se vació.
        let mut last = js.spawn(Priority::Low, |_| 7);
        wait(&last);
        assert_eq!(last.try_take(), Some(Ok(7)));
        assert!(!ran.load(Ordering::SeqCst));
    }

    #[test]
    fn cancel_in_flight_is_cooperative() {
        let js = JobSystem::new(2).expect("pool");
        let (started_tx, started_rx) = mpsc::channel();
        let mut h = js.spawn(Priority::Normal, move |token| {
            let _ = started_tx.send(());
            let start = std::time::Instant::now();
            while !token.is_cancelled() {
                if start.elapsed() > TIMEOUT {
                    return false;
                }
                std::thread::yield_now();
            }
            true
        });
        started_rx.recv_timeout(TIMEOUT).expect("job no arrancó");
        h.cancel();
        wait(&h);
        assert_eq!(h.try_take(), Some(Ok(true)));
        assert_eq!(h.try_take(), None);
    }

    #[test]
    fn panic_is_captured_and_pool_survives() {
        let js = JobSystem::new(1).expect("pool");
        let mut bad = js.spawn(Priority::Normal, |_| -> i32 { panic!("boom") });
        wait(&bad);
        assert_eq!(bad.try_take(), Some(Err(JobError::Panicked("boom".into()))));
        let mut good = js.spawn(Priority::Normal, |_| 42);
        wait(&good);
        assert_eq!(good.try_take(), Some(Ok(42)));
        assert_eq!(js.running(), 0);
    }

    #[test]
    fn counters_track_queue_and_running() {
        let js = JobSystem::new(1).expect("pool");
        assert_eq!((js.queued(), js.running()), (0, 0));
        let (blocker, release) = block_worker(&js);
        assert_eq!(js.running(), 1);
        let handles: Vec<_> = (0..3)
            .map(|i| js.spawn(Priority::Low, move |_| i))
            .collect();
        assert_eq!(js.queued(), 3);
        release.send(()).expect("release");
        wait(&blocker);
        for h in &handles {
            wait(h);
        }
        assert_eq!(js.queued(), 0);
        // `running` se decrementa antes de marcar terminado.
        assert_eq!(js.running(), 0);
    }

    #[test]
    fn many_jobs_complete() {
        let js = JobSystem::new(4).expect("pool");
        let mut handles: Vec<_> = (0..1000_u64)
            .map(|i| {
                let p = match i % 4 {
                    0 => Priority::Low,
                    1 => Priority::Normal,
                    2 => Priority::High,
                    _ => Priority::Critical,
                };
                js.spawn(p, move |_| i * 2)
            })
            .collect();
        let mut sum = 0;
        for h in &mut handles {
            wait(h);
            sum += h.try_take().expect("terminado").expect("ok");
        }
        assert_eq!(sum, (0..1000_u64).map(|i| i * 2).sum());
    }
}
