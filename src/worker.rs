//! Download queue actor: global N-slot FIFO gate (default 3 slots).
//!
//! Ports `worker.ts` semantics: one global gate, FIFO order, per-job retries
//! with backoff, cancellation, and a status vocabulary the UI can render.
//!
//! Concurrency model (rust-core standards): the actor owns all mutable state;
//! commands arrive on an `mpsc`, progress/results come back on an internal
//! `mpsc`, and observers get events on a `broadcast` channel. No lock is held
//! across an `.await`, and the actor itself never blocks.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{broadcast, mpsc};

use crate::downloader::{CancelFlag, DownloadOutcome, Progress};
use crate::error::{AppError, Result};

/// One file to download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadJob {
    pub transfer_id: i64,
    pub url: String,
    pub dest: PathBuf,
    pub expected_size: u64,
    pub label: String,
}

/// Progress callback handed to an engine implementation.
pub type ProgressSink = Arc<dyn Fn(Progress) + Send + Sync>;

/// Engine abstraction so tests never touch the network.
#[async_trait::async_trait]
pub trait DownloadEngine: Send + Sync + 'static {
    async fn download(
        &self,
        job: DownloadJob,
        cancel: CancelFlag,
        progress: ProgressSink,
    ) -> Result<DownloadOutcome>;
}

/// Production engine backed by [`crate::downloader::Downloader`].
pub struct RealEngine {
    pub downloader: crate::downloader::Downloader,
}

#[async_trait::async_trait]
impl DownloadEngine for RealEngine {
    async fn download(
        &self,
        job: DownloadJob,
        cancel: CancelFlag,
        progress: ProgressSink,
    ) -> Result<DownloadOutcome> {
        let request = crate::downloader::DownloadRequest::new(
            job.url.clone(),
            job.dest.clone(),
            job.expected_size,
        );
        self.downloader
            .download(&request, &cancel, move |p| progress(p))
            .await
    }
}

/// Commands accepted by the queue actor.
#[derive(Debug)]
pub enum QueueCommand {
    /// Enqueue a job; enqueueing an id that is already queued/active is a no-op.
    Add(DownloadJob),
    /// Cancel one transfer (active or queued).
    Cancel(i64),
    /// Re-enqueue a previously failed transfer with a fresh attempt budget.
    Retry(i64),
    /// Drop everything pending (active jobs are cancelled).
    Clear,
    /// Stop the actor after finishing in-flight work.
    Shutdown,
}

/// Events observed by the UI.
#[derive(Debug, Clone)]
pub enum QueueEvent {
    Queued {
        id: i64,
        label: String,
    },
    Started {
        id: i64,
        label: String,
        slot: usize,
        attempt: u32,
    },
    Progress {
        id: i64,
        progress: Progress,
    },
    Completed {
        id: i64,
        bytes: u64,
    },
    Failed {
        id: i64,
        error: String,
        attempt: u32,
    },
    Cancelled {
        id: i64,
    },
    /// Nothing queued and nothing active.
    Idle,
}

/// Queue configuration.
#[derive(Debug, Clone)]
pub struct QueueConfig {
    pub slots: usize,
    pub max_attempts: u32,
    /// Base backoff between attempts (`attempt * base`).
    pub retry_backoff: Duration,
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            slots: 3,
            max_attempts: 3,
            retry_backoff: Duration::from_secs(2),
        }
    }
}

/// Handle used by the UI/service to talk to the actor.
#[derive(Clone)]
pub struct QueueHandle {
    commands: mpsc::UnboundedSender<QueueCommand>,
}

impl QueueHandle {
    pub fn add(&self, job: DownloadJob) -> Result<()> {
        self.send(QueueCommand::Add(job))
    }

    pub fn cancel(&self, transfer_id: i64) -> Result<()> {
        self.send(QueueCommand::Cancel(transfer_id))
    }

    pub fn retry(&self, transfer_id: i64) -> Result<()> {
        self.send(QueueCommand::Retry(transfer_id))
    }

    pub fn clear(&self) -> Result<()> {
        self.send(QueueCommand::Clear)
    }

    pub fn shutdown(&self) -> Result<()> {
        self.send(QueueCommand::Shutdown)
    }

    fn send(&self, command: QueueCommand) -> Result<()> {
        self.commands
            .send(command)
            .map_err(|_| AppError::Config("la cola de descargas está detenida".to_string()))
    }
}

enum Internal {
    Progress(i64, Progress),
    Done(i64, Result<DownloadOutcome>),
    RetryReady(DownloadJob, u32),
}

#[derive(Debug, Default)]
struct State {
    pending: VecDeque<DownloadJob>,
    active: HashMap<i64, CancelFlag>,
    attempts: HashMap<i64, u32>,
    jobs: HashMap<i64, DownloadJob>,
}

/// Spawn the actor. The returned handle is cheap to clone.
pub fn spawn(
    engine: Arc<dyn DownloadEngine>,
    config: QueueConfig,
) -> (QueueHandle, broadcast::Receiver<QueueEvent>) {
    let (command_tx, command_rx) = mpsc::unbounded_channel();
    let (event_tx, event_rx) = broadcast::channel(512);
    let (internal_tx, internal_rx) = mpsc::unbounded_channel();

    let handle = QueueHandle {
        commands: command_tx,
    };
    tokio::spawn(run_actor(
        engine,
        config,
        command_rx,
        internal_tx,
        internal_rx,
        event_tx,
    ));
    (handle, event_rx)
}

async fn run_actor(
    engine: Arc<dyn DownloadEngine>,
    config: QueueConfig,
    mut command_rx: mpsc::UnboundedReceiver<QueueCommand>,
    internal_tx: mpsc::UnboundedSender<Internal>,
    mut internal_rx: mpsc::UnboundedReceiver<Internal>,
    event_tx: broadcast::Sender<QueueEvent>,
) {
    let mut state = State::default();
    let slots = config.slots.max(1);

    loop {
        dispatch(&engine, &config, slots, &mut state, &internal_tx, &event_tx);

        if state.active.is_empty() && state.pending.is_empty() {
            let _ = event_tx.send(QueueEvent::Idle);
        }

        tokio::select! {
            command = command_rx.recv() => {
                match command {
                    Some(QueueCommand::Add(job)) => {
                        if state.active.contains_key(&job.transfer_id)
                            || state.pending.iter().any(|p| p.transfer_id == job.transfer_id)
                        {
                            continue; // idempotent add
                        }
                        state.attempts.insert(job.transfer_id, 1);
                        state.jobs.insert(job.transfer_id, job.clone());
                        state.pending.push_back(job.clone());
                        let _ = event_tx.send(QueueEvent::Queued { id: job.transfer_id, label: job.label });
                    }
                    Some(QueueCommand::Cancel(id)) => {
                        if let Some(flag) = state.active.get(&id) {
                            flag.cancel();
                        }
                        state.pending.retain(|job| job.transfer_id != id);
                        let _ = event_tx.send(QueueEvent::Cancelled { id });
                    }
                    Some(QueueCommand::Retry(id)) => {
                        if state.active.contains_key(&id) { continue; }
                        if let Some(job) = state.jobs.get(&id).cloned() {
                            state.attempts.insert(id, 1);
                            state.pending.push_back(job);
                        }
                    }
                    Some(QueueCommand::Clear) => {
                        for flag in state.active.values() {
                            flag.cancel();
                        }
                        state.pending.clear();
                    }
                    Some(QueueCommand::Shutdown) | None => {
                        for flag in state.active.values() {
                            flag.cancel();
                        }
                        return;
                    }
                }
            }
            internal = internal_rx.recv() => {
                match internal {
                    Some(Internal::Progress(id, progress)) => {
                        let _ = event_tx.send(QueueEvent::Progress { id, progress });
                    }
                    Some(Internal::RetryReady(job, attempt)) => {
                        state.attempts.insert(job.transfer_id, attempt);
                        state.pending.push_back(job);
                    }
                    Some(Internal::Done(id, result)) => {
                        state.active.remove(&id);
                        let attempt = *state.attempts.get(&id).unwrap_or(&1);

                        match result {
                            Ok(DownloadOutcome::Completed { bytes }) => {
                                state.jobs.remove(&id);
                                state.attempts.remove(&id);
                                let _ = event_tx.send(QueueEvent::Completed { id, bytes });
                            }
                            Ok(DownloadOutcome::RangeIgnored { bytes_on_disk }) => {
                                // Resume impossible: accept the existing bytes when
                                // there is data, otherwise retry from scratch.
                                if bytes_on_disk > 0 {
                                    state.jobs.remove(&id);
                                    state.attempts.remove(&id);
                                    let _ = event_tx.send(QueueEvent::Completed { id, bytes: bytes_on_disk });
                                } else {
                                    requeue_or_fail(
                                        &config, &mut state, &internal_tx, &event_tx, id, attempt,
                                        "el CDN no admite reanudación".to_string(),
                                    );
                                }
                            }
                            Ok(DownloadOutcome::Cancelled { .. }) => {
                                state.jobs.remove(&id);
                                state.attempts.remove(&id);
                                let _ = event_tx.send(QueueEvent::Cancelled { id });
                            }
                            Ok(DownloadOutcome::Failed { error, .. }) => {
                                requeue_or_fail(&config, &mut state, &internal_tx, &event_tx, id, attempt, error);
                            }
                            Err(err) => {
                                state.jobs.remove(&id);
                                state.attempts.remove(&id);
                                let _ = event_tx.send(QueueEvent::Failed { id, error: err.to_string(), attempt });
                            }
                        }
                    }
                    None => return,
                }
            }
        }
    }
}

fn requeue_or_fail(
    config: &QueueConfig,
    state: &mut State,
    internal_tx: &mpsc::UnboundedSender<Internal>,
    event_tx: &broadcast::Sender<QueueEvent>,
    id: i64,
    attempt: u32,
    error: String,
) {
    if attempt >= config.max_attempts {
        state.jobs.remove(&id);
        state.attempts.remove(&id);
        let _ = event_tx.send(QueueEvent::Failed { id, error, attempt });
        return;
    }

    let Some(job) = state.jobs.get(&id).cloned() else {
        let _ = event_tx.send(QueueEvent::Failed { id, error, attempt });
        return;
    };

    let _ = event_tx.send(QueueEvent::Failed {
        id,
        error: error.clone(),
        attempt,
    });

    // Backoff then requeue, so a failing file does not spin the slot.
    let tx = internal_tx.clone();
    let delay = config.retry_backoff.saturating_mul(attempt);
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        let _ = tx.send(Internal::RetryReady(job, attempt + 1));
    });
}

fn dispatch(
    engine: &Arc<dyn DownloadEngine>,
    config: &QueueConfig,
    slots: usize,
    state: &mut State,
    internal_tx: &mpsc::UnboundedSender<Internal>,
    event_tx: &broadcast::Sender<QueueEvent>,
) {
    while state.active.len() < slots {
        let Some(job) = state.pending.pop_front() else {
            break;
        };
        if state.active.contains_key(&job.transfer_id) {
            continue;
        }

        let slot = state.active.len() + 1;
        let attempt = *state.attempts.get(&job.transfer_id).unwrap_or(&1);
        let _ = event_tx.send(QueueEvent::Started {
            id: job.transfer_id,
            label: job.label.clone(),
            slot,
            attempt,
        });

        let cancel = CancelFlag::new();
        state.active.insert(job.transfer_id, cancel.clone());

        let engine = engine.clone();
        let internal_tx = internal_tx.clone();
        let id = job.transfer_id;
        let progress_sink: ProgressSink = {
            let internal_tx = internal_tx.clone();
            Arc::new(move |progress: Progress| {
                let _ = internal_tx.send(Internal::Progress(id, progress));
            })
        };
        let _ = config; // config kept for future per-slot policy

        tokio::spawn(async move {
            let outcome = engine.download(job, cancel, progress_sink).await;
            let _ = internal_tx.send(Internal::Done(id, outcome));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Engine that records concurrency and completes when released.
    struct GatedEngine {
        current: AtomicUsize,
        max_seen: AtomicUsize,
        started: Mutex<Vec<i64>>,
        released: Arc<std::sync::atomic::AtomicBool>,
        fail_ids: Mutex<Vec<i64>>,
        progress: bool,
    }

    impl GatedEngine {
        fn new(progress: bool) -> Arc<Self> {
            Arc::new(Self {
                current: AtomicUsize::new(0),
                max_seen: AtomicUsize::new(0),
                started: Mutex::new(Vec::new()),
                released: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                fail_ids: Mutex::new(Vec::new()),
                progress,
            })
        }

        fn release(&self) {
            self.released.store(true, Ordering::SeqCst);
        }
    }

    #[async_trait::async_trait]
    impl DownloadEngine for GatedEngine {
        async fn download(
            &self,
            job: DownloadJob,
            cancel: CancelFlag,
            progress: ProgressSink,
        ) -> Result<DownloadOutcome> {
            let now = self.current.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_seen.fetch_max(now, Ordering::SeqCst);
            self.started.lock().unwrap().push(job.transfer_id);

            if self.progress {
                progress(Progress {
                    bytes_done: 50,
                    total_bytes: 100,
                    speed_bps: 5.0,
                });
            }

            loop {
                if cancel.is_cancelled() {
                    self.current.fetch_sub(1, Ordering::SeqCst);
                    return Ok(DownloadOutcome::Cancelled { bytes_on_disk: 0 });
                }
                if self.released.load(Ordering::SeqCst) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }

            self.current.fetch_sub(1, Ordering::SeqCst);
            if self.fail_ids.lock().unwrap().contains(&job.transfer_id) {
                return Ok(DownloadOutcome::Failed {
                    error: "boom".into(),
                    bytes_on_disk: 0,
                });
            }
            Ok(DownloadOutcome::Completed { bytes: 100 })
        }
    }

    fn job(id: i64) -> DownloadJob {
        DownloadJob {
            transfer_id: id,
            url: "https://dl.torbox.app/x".into(),
            dest: PathBuf::from(format!("C:/tmp/{id}.mkv")),
            expected_size: 100,
            label: format!("file{id}"),
        }
    }

    async fn collect_until<F>(
        rx: &mut broadcast::Receiver<QueueEvent>,
        mut predicate: F,
    ) -> Vec<QueueEvent>
    where
        F: FnMut(&QueueEvent) -> bool,
    {
        let mut seen = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Ok(event)) => {
                    let done = predicate(&event);
                    seen.push(event);
                    if done {
                        return seen;
                    }
                }
                _ => return seen,
            }
        }
    }

    #[tokio::test]
    async fn never_exceeds_slot_limit_and_keeps_fifo() {
        let engine = GatedEngine::new(false);
        let (handle, mut events) = spawn(
            engine.clone(),
            QueueConfig {
                slots: 3,
                max_attempts: 1,
                retry_backoff: Duration::from_millis(1),
            },
        );

        for id in 1..=6 {
            handle.add(job(id)).unwrap();
        }

        // Three slots are taken; the rest stay queued.
        let started = collect_until(&mut events, |_| false).await;
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(
            engine.current.load(Ordering::SeqCst),
            3,
            "only 3 download at a time"
        );
        assert_eq!(engine.max_seen.load(Ordering::SeqCst), 3);
        assert_eq!(
            engine.started.lock().unwrap().as_slice(),
            &[1, 2, 3],
            "FIFO order"
        );

        // Release everything and wait for completion.
        engine.release();
        let mut completed = 0;
        let mut all = started;
        while completed < 6 {
            match tokio::time::timeout(Duration::from_secs(5), events.recv()).await {
                Ok(Ok(QueueEvent::Completed { .. })) => {
                    completed += 1;
                    // Release again so the next batch starts.
                    if completed % 3 == 0 {
                        engine.release();
                    }
                }
                Ok(Ok(other)) => all.push(other),
                _ => break,
            }
        }
        assert_eq!(completed, 6, "every job completed");
        assert!(engine.max_seen.load(Ordering::SeqCst) <= 3);
    }

    #[tokio::test]
    async fn add_is_idempotent_per_transfer() {
        let engine = GatedEngine::new(false);
        let (handle, mut events) = spawn(engine.clone(), QueueConfig::default());
        handle.add(job(7)).unwrap();
        handle.add(job(7)).unwrap();
        handle.add(job(7)).unwrap();

        let _ = collect_until(&mut events, |e| matches!(e, QueueEvent::Started { .. })).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            engine.started.lock().unwrap().len(),
            1,
            "duplicate adds are ignored"
        );
        engine.release();
    }

    #[tokio::test]
    async fn progress_and_completion_events_reach_the_observer() {
        let engine = GatedEngine::new(true);
        engine.release();
        let (handle, mut events) = spawn(
            engine,
            QueueConfig {
                slots: 1,
                max_attempts: 1,
                retry_backoff: Duration::from_millis(1),
            },
        );
        handle.add(job(11)).unwrap();

        let events =
            collect_until(&mut events, |e| matches!(e, QueueEvent::Completed { .. })).await;
        assert!(
            events
                .iter()
                .any(|e| matches!(e, QueueEvent::Progress { id: 11, .. }))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, QueueEvent::Completed { id: 11, bytes: 100 }))
        );
    }

    #[tokio::test]
    async fn cancel_stops_an_active_download() {
        let engine = GatedEngine::new(false);
        let (handle, mut events) = spawn(
            engine.clone(),
            QueueConfig {
                slots: 1,
                max_attempts: 1,
                retry_backoff: Duration::from_millis(1),
            },
        );
        handle.add(job(21)).unwrap();
        let _ = collect_until(&mut events, |e| matches!(e, QueueEvent::Started { .. })).await;
        handle.cancel(21).unwrap();

        let events =
            collect_until(&mut events, |e| matches!(e, QueueEvent::Cancelled { .. })).await;
        assert!(
            events
                .iter()
                .any(|e| matches!(e, QueueEvent::Cancelled { id: 21 }))
        );
    }

    #[tokio::test]
    async fn retries_then_fails_after_max_attempts() {
        let engine = GatedEngine::new(false);
        engine.fail_ids.lock().unwrap().push(31);
        engine.release();
        let (handle, mut events) = spawn(
            engine,
            QueueConfig {
                slots: 1,
                max_attempts: 3,
                retry_backoff: Duration::from_millis(1),
            },
        );
        handle.add(job(31)).unwrap();

        let mut attempts = 0;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(remaining, events.recv()).await {
                Ok(Ok(QueueEvent::Failed { attempt, .. })) => {
                    attempts = attempts.max(attempt);
                }
                Ok(Ok(QueueEvent::Idle)) if attempts >= 3 => break,
                Ok(Ok(_)) => {}
                _ => break,
            }
        }
        assert_eq!(attempts, 3, "three attempts before giving up");
    }
}
