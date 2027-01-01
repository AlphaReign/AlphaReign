//! Background work for AlphaReign: a persistent job queue and a scheduler.
//!
//! Jobs are rows in the `job` table, so queued work survives a restart.
//! Each job kind has one handler and a concurrency limit. A failed job is
//! retried with a growing delay until its attempts run out.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use ar_db::rusqlite::{self, OptionalExtension, params};
use ar_db::{Db, DbResult, now};
use async_trait::async_trait;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Notify, Semaphore, broadcast, watch};

/// Code that runs one kind of job.
#[async_trait]
pub trait JobHandler: Send + Sync + 'static {
    /// Do the work. An `Err` counts as a failed attempt and is shown to the admin.
    async fn run(&self, payload: Value) -> Result<Value, String>;

    /// How many jobs of this kind may run at once.
    fn concurrency(&self) -> usize {
        1
    }

    /// Whether a job of this kind could make progress if it started now, with `running` jobs of
    /// the kind running already (some of them perhaps only just started). While this is false,
    /// no job of the kind is started: they keep their place in the queue and take no worker,
    /// instead of starting only to wait. It is asked again each time the queue is looked at
    /// (at least every second), and before each job of the kind is started.
    fn ready(&self, running: usize) -> bool {
        let _ = running;
        true
    }

    /// Called once when a job of this kind failed its last attempt, with the error it ended with:
    /// for leaving what the job was about in a state a person can see, instead of half done.
    async fn failed_for_good(&self, payload: Value, error: &str) {
        let _ = (payload, error);
    }
}

/// The priority of a job that runs on a schedule. Higher than any job started another way.
pub const SCHEDULED_PRIORITY: i64 = 100;

#[derive(Debug, Clone, Serialize)]
pub struct JobEvent {
    pub id: i64,
    pub kind: String,
    pub state: &'static str,
}

/// Where one job is: its kind, state, and the result or error it ended with.
#[derive(Debug, Clone)]
pub struct JobOutcome {
    pub kind: String,
    pub state: String,
    pub result: Option<Value>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobRow {
    pub id: i64,
    pub kind: String,
    pub state: String,
    pub priority: i64,
    pub attempts: i64,
    pub max_attempts: i64,
    pub run_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub error: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleRow {
    pub kind: String,
    pub interval_secs: i64,
    pub last_run_at: Option<i64>,
    pub next_run_at: i64,
}

struct Claimed {
    id: i64,
    kind: String,
    payload: String,
    attempts: i64,
    max_attempts: i64,
}

#[derive(Clone)]
pub struct Jobs {
    db: Db,
    handlers: Arc<RwLock<HashMap<String, Arc<dyn JobHandler>>>>,
    running: Arc<RwLock<HashMap<String, usize>>>,
    wake: Arc<Notify>,
    events: broadcast::Sender<JobEvent>,
    workers: Arc<Semaphore>,
    /// Turns true when the server stops.
    shutdown: Arc<RwLock<Option<watch::Receiver<bool>>>>,
}

/// A stop of the whole server reaches the programs of a job and the server in the same moment. So long a job that failed
/// waits to hear of it.
const HEARS_OF_A_STOP: Duration = Duration::from_millis(500);

impl Jobs {
    /// `max_workers` is the limit across all job kinds.
    pub fn new(db: Db, max_workers: usize) -> Self {
        let (events, _) = broadcast::channel(256);
        Self {
            db,
            handlers: Arc::default(),
            running: Arc::default(),
            wake: Arc::new(Notify::new()),
            events,
            workers: Arc::new(Semaphore::new(max_workers.max(1))),
            shutdown: Arc::default(),
        }
    }

    pub fn register(&self, kind: &str, handler: impl JobHandler) {
        self.handlers.write().unwrap_or_else(|p| p.into_inner()).insert(kind.to_string(), Arc::new(handler));
    }

    /// Job state changes, for the live update channel.
    pub fn subscribe(&self) -> broadcast::Receiver<JobEvent> {
        self.events.subscribe()
    }

    /// Add a job to run as soon as a worker is free. Higher priority runs first.
    pub fn enqueue(&self, kind: &str, payload: Value, priority: i64) -> DbResult<i64> {
        self.insert_job(kind, payload, priority, now(), false)
    }

    /// Add a job if an identical `(kind, payload)` is not already waiting in `queued` state.
    pub fn enqueue_unique(&self, kind: &str, payload: Value, priority: i64) -> DbResult<i64> {
        self.insert_job(kind, payload, priority, now(), true)
    }

    pub fn enqueue_at(&self, kind: &str, payload: Value, priority: i64, run_at: i64) -> DbResult<i64> {
        // Delayed future jobs coalesce with an already-queued identical job so retry/poll loops
        // never pile up duplicate future rows.
        let t = now();
        self.insert_job(kind, payload, priority, run_at, run_at > t)
    }

    fn insert_job(&self, kind: &str, payload: Value, priority: i64, run_at: i64, deduplicate: bool) -> DbResult<i64> {
        let payload_text = payload.to_string();
        let (id, created) = {
            let conn = self.db.write();
            let existing: Option<i64> = if deduplicate {
                conn.query_row(
                    "SELECT id FROM job WHERE kind = ?1 AND payload = ?2 AND state = 'queued' ORDER BY id LIMIT 1",
                    params![kind, payload_text],
                    |r| r.get(0),
                )
                .optional()?
            } else {
                None
            };
            if let Some(id) = existing {
                conn.execute(
                    "UPDATE job SET priority = max(priority, ?1), run_at = min(run_at, ?2) WHERE id = ?3",
                    params![priority, run_at, id],
                )?;
                (id, false)
            } else {
                conn.execute(
                    "INSERT INTO job (kind, payload, state, priority, run_at, created_at)
                     VALUES (?1, ?2, 'queued', ?3, ?4, ?5)",
                    params![kind, payload_text, priority, run_at, now()],
                )?;
                (conn.last_insert_rowid(), true)
            }
        };
        if created {
            self.emit(id, kind, "queued");
        }
        self.wake.notify_one();
        Ok(id)
    }

    /// One job, or `None` when there is no such job.
    pub fn get(&self, id: i64) -> DbResult<Option<JobOutcome>> {
        Ok(self
            .db
            .read()?
            .query_row("SELECT kind, state, result, error FROM job WHERE id = ?1", [id], |r| {
                let result: Option<String> = r.get(2)?;
                Ok(JobOutcome {
                    kind: r.get(0)?,
                    state: r.get(1)?,
                    result: result.and_then(|raw| serde_json::from_str(&raw).ok()),
                    error: r.get(3)?,
                })
            })
            .optional()?)
    }

    /// Run `kind` every `interval_secs`. Calling it again changes the interval.
    pub fn schedule(&self, kind: &str, interval_secs: i64) -> DbResult<()> {
        self.schedule_with_delay(kind, interval_secs, 0)
    }

    /// Run `kind` every `interval_secs`, starting `first_delay_secs` from now when first added.
    pub fn schedule_with_delay(&self, kind: &str, interval_secs: i64, first_delay_secs: i64) -> DbResult<()> {
        self.db.write().execute(
            "INSERT INTO schedule (kind, interval_secs, next_run_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(kind) DO UPDATE SET interval_secs = excluded.interval_secs",
            params![kind, interval_secs.max(1), now() + first_delay_secs.max(0)],
        )?;
        Ok(())
    }

    pub fn list(&self, limit: i64) -> DbResult<Vec<JobRow>> {
        let conn = self.db.read()?;
        let mut stmt = conn.prepare(
            "SELECT id, kind, state, priority, attempts, max_attempts, run_at, started_at,
                    finished_at, error, created_at
             FROM job ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map([limit], |r| {
                Ok(JobRow {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    state: r.get(2)?,
                    priority: r.get(3)?,
                    attempts: r.get(4)?,
                    max_attempts: r.get(5)?,
                    run_at: r.get(6)?,
                    started_at: r.get(7)?,
                    finished_at: r.get(8)?,
                    error: r.get(9)?,
                    created_at: r.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn schedules(&self) -> DbResult<Vec<ScheduleRow>> {
        let conn = self.db.read()?;
        let mut stmt =
            conn.prepare("SELECT kind, interval_secs, last_run_at, next_run_at FROM schedule ORDER BY kind")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ScheduleRow {
                    kind: r.get(0)?,
                    interval_secs: r.get(1)?,
                    last_run_at: r.get(2)?,
                    next_run_at: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Remove finished and failed jobs older than `days`.
    pub fn prune(&self, days: i64) -> DbResult<usize> {
        let cutoff = now() - days * 86_400;
        Ok(self
            .db
            .write()
            .execute("DELETE FROM job WHERE state IN ('done', 'failed', 'cancelled') AND finished_at < ?1", [cutoff])?)
    }

    /// Run the queue until `shutdown` turns true, then wait for running jobs to end.
    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) {
        *self.shutdown.write().unwrap_or_else(|p| p.into_inner()) = Some(shutdown.clone());
        // Jobs that were running when the process last stopped go back in the queue without
        // counting the interrupted run against max_attempts.
        match self.db.write().execute(
            "UPDATE job SET state = 'queued', started_at = NULL, attempts = max(0, attempts - 1) WHERE state = 'running'",
            [],
        )
        {
            Ok(n) if n > 0 => tracing::warn!(count = n, "requeued jobs interrupted by the last shutdown"),
            Ok(_) => {}
            Err(e) => tracing::error!(error = %e, "could not requeue interrupted jobs"),
        }

        let total_workers = self.workers.available_permits() as u32;
        loop {
            if *shutdown.borrow() {
                break;
            }
            if let Err(e) = self.promote_schedules() {
                tracing::error!(error = %e, "scheduler failed");
            }
            self.start_ready_jobs();

            tokio::select! {
                _ = self.wake.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                _ = shutdown.changed() => {}
            }
        }

        // Wait for every worker permit: all running jobs have ended.
        let _ = tokio::time::timeout(Duration::from_secs(30), self.workers.acquire_many(total_workers)).await;
    }

    fn emit(&self, id: i64, kind: &str, state: &'static str) {
        let _ = self.events.send(JobEvent { id, kind: kind.to_string(), state });
    }

    /// Queue a job for every schedule that is due, unless one is already waiting or running.
    fn promote_schedules(&self) -> DbResult<()> {
        let t = now();
        let due: Vec<(String, i64)> = {
            let conn = self.db.read()?;
            let mut stmt = conn.prepare("SELECT kind, interval_secs FROM schedule WHERE next_run_at <= ?1")?;
            stmt.query_map([t], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (kind, interval) in due {
            // Only another scheduled batch run (empty `{}` payload) suppresses the schedule;
            // a single-item job of the same kind (`{"itemId": ...}`) must not skip the batch sweep.
            let active: i64 = self.db.read()?.query_row(
                "SELECT count(*) FROM job WHERE kind = ?1 AND payload = '{}' AND state IN ('queued', 'running')",
                [&kind],
                |r| r.get(0),
            )?;
            self.db.write().execute(
                "UPDATE schedule SET last_run_at = ?1, next_run_at = ?2 WHERE kind = ?3",
                params![t, t + interval, kind],
            )?;
            if active == 0 {
                // Housekeeping on a schedule is short and must not wait behind a long line of other
                // work: it runs before everything that was queued by hand or by a request.
                self.enqueue(&kind, Value::Object(Default::default()), SCHEDULED_PRIORITY)?;
            }
        }
        Ok(())
    }

    fn start_ready_jobs(&self) {
        loop {
            let Ok(permit) = self.workers.clone().try_acquire_owned() else { return };
            let claimed = match self.claim() {
                Ok(Some(job)) => job,
                Ok(None) => return,
                Err(e) => {
                    tracing::error!(error = %e, "could not claim a job");
                    return;
                }
            };
            let this = self.clone();
            tokio::spawn(async move {
                this.execute(claimed).await;
                drop(permit);
                this.wake.notify_one();
            });
        }
    }

    /// Take the best ready job whose kind has a handler and a free slot, and mark it running.
    fn claim(&self) -> DbResult<Option<Claimed>> {
        let blocked: Vec<String> = {
            let handlers = self.handlers.read().unwrap_or_else(|p| p.into_inner());
            let running = self.running.read().unwrap_or_else(|p| p.into_inner());
            running
                .iter()
                .filter(|(kind, count)| handlers.get(*kind).map(|h| **count >= h.concurrency().max(1)).unwrap_or(true))
                .map(|(kind, _)| kind.clone())
                .collect()
        };
        let known: Vec<String> = self
            .handlers
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter(|(kind, handler)| {
                let running = self.running.read().unwrap_or_else(|p| p.into_inner()).get(*kind).copied().unwrap_or(0);
                !blocked.contains(kind) && handler.ready(running)
            })
            .map(|(kind, _)| kind.clone())
            .collect();
        if known.is_empty() {
            return Ok(None);
        }

        let conn = self.db.write();
        let placeholders = vec!["?"; known.len()].join(", ");
        let sql = format!(
            "SELECT id, kind, payload, attempts, max_attempts FROM job
             WHERE state = 'queued' AND run_at <= ? AND kind IN ({placeholders})
             ORDER BY priority DESC, run_at, id LIMIT 1"
        );
        let mut args: Vec<rusqlite::types::Value> = vec![now().into()];
        args.extend(known.into_iter().map(Into::into));
        let job = conn
            .query_row(&sql, rusqlite::params_from_iter(args), |r| {
                Ok(Claimed {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    payload: r.get(2)?,
                    attempts: r.get(3)?,
                    max_attempts: r.get(4)?,
                })
            })
            .optional()?;
        let Some(job) = job else { return Ok(None) };
        conn.execute(
            "UPDATE job SET state = 'running', started_at = ?1, attempts = attempts + 1 WHERE id = ?2",
            params![now(), job.id],
        )?;
        drop(conn);
        *self.running.write().unwrap_or_else(|p| p.into_inner()).entry(job.kind.clone()).or_insert(0) += 1;
        Ok(Some(job))
    }

    async fn execute(&self, job: Claimed) {
        self.emit(job.id, &job.kind, "running");
        let handler = self.handlers.read().unwrap_or_else(|p| p.into_inner()).get(&job.kind).cloned();
        let payload: Value = serde_json::from_str(&job.payload).unwrap_or(Value::Null);
        let kept = (handler.clone(), payload.clone());

        let outcome = match handler {
            Some(handler) => {
                // A panic in a handler must not take the queue down with it.
                match tokio::spawn(async move { handler.run(payload).await }).await {
                    Ok(result) => result,
                    Err(e) => Err(format!("job crashed: {e}")),
                }
            }
            None => Err("no handler is registered for this job kind".to_string()),
        };

        let stops = || {
            let shutdown = self.shutdown.read().unwrap_or_else(|p| p.into_inner());
            shutdown.as_ref().is_some_and(|stop| *stop.borrow())
        };
        if outcome.is_err() && !stops() {
            tokio::time::sleep(HEARS_OF_A_STOP).await;
        }

        if let Some(count) = self.running.write().unwrap_or_else(|p| p.into_inner()).get_mut(&job.kind) {
            *count = count.saturating_sub(1);
        }

        let attempt = job.attempts + 1;
        let written = match outcome {
            Ok(result) => {
                self.emit(job.id, &job.kind, "done");
                self.db.write().execute(
                    "UPDATE job SET state = 'done', finished_at = ?1, result = ?2, error = NULL WHERE id = ?3",
                    params![now(), result.to_string(), job.id],
                )
            }
            // What failed while the server stops was no try, and nothing is given up for it: it runs again after the start.
            Err(error) if stops() => {
                tracing::info!(job = job.id, kind = %job.kind, %error, "the server stops; the job begins anew after the start");
                self.db.write().execute(
                    "UPDATE job SET state = 'queued', started_at = NULL, attempts = max(0, attempts - 1) WHERE id = ?1",
                    [job.id],
                )
            }
            Err(error) if attempt < job.max_attempts => {
                let delay = 30 * (1_i64 << (attempt - 1).min(10));
                tracing::warn!(job = job.id, kind = %job.kind, attempt, %error, "job failed, will retry in {delay}s");
                self.emit(job.id, &job.kind, "queued");
                self.db.write().execute(
                    "UPDATE job SET state = 'queued', run_at = ?1, error = ?2 WHERE id = ?3",
                    params![now() + delay, error, job.id],
                )
            }
            Err(error) => {
                tracing::error!(job = job.id, kind = %job.kind, %error, "job failed for the last time");
                if let (Some(handler), payload) = kept {
                    // In a task of its own, so that a panic there cannot leave the job running.
                    let why = error.clone();
                    let _ = tokio::spawn(async move { handler.failed_for_good(payload, &why).await }).await;
                }
                self.emit(job.id, &job.kind, "failed");
                self.db.write().execute(
                    "UPDATE job SET state = 'failed', finished_at = ?1, error = ?2 WHERE id = ?3",
                    params![now(), error, job.id],
                )
            }
        };
        if let Err(e) = written {
            tracing::error!(job = job.id, error = %e, "could not record the job result");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Count(Arc<AtomicUsize>);
    #[async_trait]
    impl JobHandler for Count {
        async fn run(&self, _payload: Value) -> Result<Value, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(json!({"ok": true}))
        }
    }

    struct AlwaysFails;
    #[async_trait]
    impl JobHandler for AlwaysFails {
        async fn run(&self, _payload: Value) -> Result<Value, String> {
            Err("boom".into())
        }
    }

    async fn wait_for(jobs: &Jobs, id: i64, state: &str) -> JobRow {
        for _ in 0..200 {
            if let Some(row) = jobs.list(50).unwrap().into_iter().find(|j| j.id == id && j.state == state) {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("job {id} never reached state {state}");
    }

    /// Runs only while its gate is open, and notes the order its jobs ran in.
    struct Gated {
        open: Arc<std::sync::atomic::AtomicBool>,
        order: Arc<std::sync::Mutex<Vec<i64>>>,
    }
    #[async_trait]
    impl JobHandler for Gated {
        async fn run(&self, payload: Value) -> Result<Value, String> {
            self.order.lock().unwrap().push(payload["n"].as_i64().unwrap());
            Ok(json!({}))
        }
        fn ready(&self, running: usize) -> bool {
            // Like the Usenet line: only when nothing of the kind has just started.
            self.open.load(Ordering::SeqCst) && running == 0
        }
    }

    #[tokio::test]
    async fn a_kind_that_cannot_go_on_keeps_its_place_and_takes_no_worker() {
        // One worker for everything: a waiting job that took it would stop the other kind.
        let jobs = Jobs::new(Db::open_temp().unwrap(), 1);
        let open = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        jobs.register("gated", Gated { open: open.clone(), order: order.clone() });
        let counter = Arc::new(AtomicUsize::new(0));
        jobs.register("count", Count(counter.clone()));
        let (stop, shutdown) = watch::channel(false);
        let runner = tokio::spawn({
            let jobs = jobs.clone();
            async move { jobs.run(shutdown).await }
        });

        let gated: Vec<i64> = (1..=3).map(|n| jobs.enqueue("gated", json!({"n": n}), 10).unwrap()).collect();
        // Queued after them and with a lower priority, the other kind still runs at once.
        let other = jobs.enqueue("count", json!({}), 0).unwrap();
        wait_for(&jobs, other, "done").await;
        for id in &gated {
            assert_eq!(jobs.list(50).unwrap().iter().find(|j| j.id == *id).unwrap().state, "queued");
        }

        // Open: they run, in the order they were queued.
        open.store(true, Ordering::SeqCst);
        wait_for(&jobs, gated[2], "done").await;
        assert_eq!(*order.lock().unwrap(), vec![1, 2, 3]);

        stop.send(true).unwrap();
        runner.await.unwrap();
    }

    #[tokio::test]
    async fn runs_a_queued_job() {
        let jobs = Jobs::new(Db::open_temp().unwrap(), 2);
        let counter = Arc::new(AtomicUsize::new(0));
        jobs.register("count", Count(counter.clone()));
        let (stop, shutdown) = watch::channel(false);
        let runner = tokio::spawn({
            let jobs = jobs.clone();
            async move { jobs.run(shutdown).await }
        });

        let id = jobs.enqueue("count", json!({}), 0).unwrap();
        wait_for(&jobs, id, "done").await;
        assert_eq!(counter.load(Ordering::SeqCst), 1);

        stop.send(true).unwrap();
        runner.await.unwrap();
    }

    #[tokio::test]
    async fn a_failed_job_is_queued_again_with_a_delay() {
        let jobs = Jobs::new(Db::open_temp().unwrap(), 2);
        jobs.register("fail", AlwaysFails);
        let (stop, shutdown) = watch::channel(false);
        let runner = tokio::spawn({
            let jobs = jobs.clone();
            async move { jobs.run(shutdown).await }
        });

        let id = jobs.enqueue("fail", json!({}), 0).unwrap();
        for _ in 0..200 {
            let row = jobs.list(10).unwrap().into_iter().find(|j| j.id == id).unwrap();
            if row.attempts == 1 && row.state == "queued" {
                assert!(row.run_at > now());
                assert_eq!(row.error.as_deref(), Some("boom"));
                stop.send(true).unwrap();
                runner.await.unwrap();
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the failed job was never requeued");
    }

    /// Fails every time and notes each payload it was given up on.
    struct FailsAndNotes(Arc<std::sync::Mutex<Vec<(Value, String)>>>);
    #[async_trait]
    impl JobHandler for FailsAndNotes {
        async fn run(&self, _payload: Value) -> Result<Value, String> {
            Err("the name is too long".into())
        }
        async fn failed_for_good(&self, payload: Value, error: &str) {
            self.0.lock().unwrap().push((payload, error.to_string()));
        }
    }

    #[tokio::test]
    async fn a_job_that_fails_its_last_attempt_tells_its_handler_once() {
        let db = Db::open_temp().unwrap();
        let jobs = Jobs::new(db.clone(), 1);
        let noted = Arc::new(std::sync::Mutex::new(Vec::new()));
        jobs.register("fail", FailsAndNotes(noted.clone()));
        let id = jobs.enqueue("fail", json!({"downloadId": 621}), 0).unwrap();
        // Two attempts were used up already; this is the last.
        db.write().execute("UPDATE job SET attempts = 2 WHERE id = ?1", [id]).unwrap();
        let (stop, shutdown) = watch::channel(false);
        let runner = tokio::spawn({
            let jobs = jobs.clone();
            async move { jobs.run(shutdown).await }
        });
        wait_for(&jobs, id, "failed").await;
        stop.send(true).unwrap();
        runner.await.unwrap();
        assert_eq!(*noted.lock().unwrap(), vec![(json!({"downloadId": 621}), "the name is too long".to_string())]);
    }

    /// Fails in the moment in which the server is told to stop.
    struct FailsWithTheServer(watch::Sender<bool>, Arc<std::sync::Mutex<Vec<(Value, String)>>>);
    #[async_trait]
    impl JobHandler for FailsWithTheServer {
        async fn run(&self, _payload: Value) -> Result<Value, String> {
            let stop = self.0.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(50)).await;
                stop.send_replace(true);
            });
            Err("ffprobe: it was ended by signal 15".into())
        }
        async fn failed_for_good(&self, payload: Value, error: &str) {
            self.1.lock().unwrap().push((payload, error.to_string()));
        }
    }

    #[tokio::test]
    async fn what_fails_while_the_server_stops_was_no_try() {
        let db = Db::open_temp().unwrap();
        let jobs = Jobs::new(db.clone(), 1);
        let (stop, shutdown) = watch::channel(false);
        let noted = Arc::new(std::sync::Mutex::new(Vec::new()));
        jobs.register("fail", FailsWithTheServer(stop, noted.clone()));
        let id = jobs.enqueue("fail", json!({}), 0).unwrap();
        db.write().execute("UPDATE job SET attempts = 2 WHERE id = ?1", [id]).unwrap();
        jobs.run(shutdown).await;
        let row = jobs.list(5).unwrap().into_iter().find(|job| job.id == id).unwrap();
        assert_eq!((row.state.as_str(), row.attempts), ("queued", 2));
        assert!(noted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_schedule_queues_its_job() {
        let jobs = Jobs::new(Db::open_temp().unwrap(), 2);
        let counter = Arc::new(AtomicUsize::new(0));
        jobs.register("tick", Count(counter.clone()));
        jobs.schedule("tick", 3600).unwrap();
        let (stop, shutdown) = watch::channel(false);
        let runner = tokio::spawn({
            let jobs = jobs.clone();
            async move { jobs.run(shutdown).await }
        });

        for _ in 0..200 {
            if counter.load(Ordering::SeqCst) == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        let schedule = &jobs.schedules().unwrap()[0];
        assert!(schedule.next_run_at > now() + 3000);

        stop.send(true).unwrap();
        runner.await.unwrap();
    }

    #[tokio::test]
    async fn duplicate_queued_jobs_merge_and_interrupted_jobs_keep_their_attempts() {
        let db = Db::open_temp().unwrap();
        let jobs = Jobs::new(db.clone(), 1);
        let t = now();
        let first = jobs.enqueue_at("work", json!({"id": 7}), 5, t + 60).unwrap();
        let second = jobs.enqueue_at("work", json!({"id": 7}), 20, t + 10).unwrap();
        assert_eq!(first, second);
        let rows = jobs.list(10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].priority, 20);
        assert_eq!(rows[0].run_at, t + 10);

        // Simulate a job that was on its first attempt when the process stopped.
        db.write()
            .execute("UPDATE job SET state = 'running', attempts = 1, run_at = ?1 WHERE id = ?2", params![t, first])
            .unwrap();
        let counter = Arc::new(AtomicUsize::new(0));
        jobs.register("work", Count(counter.clone()));
        let (stop, shutdown) = watch::channel(false);
        let runner = tokio::spawn({
            let jobs = jobs.clone();
            async move { jobs.run(shutdown).await }
        });
        wait_for(&jobs, first, "done").await;
        stop.send(true).unwrap();
        runner.await.unwrap();
        assert_eq!(jobs.list(10).unwrap()[0].attempts, 1);
    }

    #[tokio::test]
    async fn single_item_job_does_not_suppress_due_schedule() {
        let db = Db::open_temp().unwrap();
        let jobs = Jobs::new(db.clone(), 2);
        // Queue a single-item job far in the future so it stays queued.
        jobs.enqueue_at("sweep", json!({"itemId": 42}), 10, now() + 3600).unwrap();
        let counter = Arc::new(AtomicUsize::new(0));
        jobs.register("sweep", Count(counter.clone()));
        jobs.schedule("sweep", 3600).unwrap();
        let (stop, shutdown) = watch::channel(false);
        let runner = tokio::spawn({
            let jobs = jobs.clone();
            async move { jobs.run(shutdown).await }
        });
        for _ in 0..200 {
            if counter.load(Ordering::SeqCst) == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        stop.send(true).unwrap();
        runner.await.unwrap();
    }
}
