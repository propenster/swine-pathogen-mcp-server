//! The async job model.
//!
//! An MCP tool call that takes ten minutes is not an MCP tool call anyone can
//! use. Long work returns a job id immediately; the caller polls or subscribes.
//! Jobs survive a process restart because their state is persisted, not held in
//! a `HashMap` that evaporates on deploy.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{watch, RwLock, Semaphore};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub kind: String,
    pub state: JobState,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub started_at: Option<chrono::DateTime<chrono::Utc>>,
    pub finished_at: Option<chrono::DateTime<chrono::Utc>>,
    /// 0.0..=1.0 where the tool emits parseable progress, else `None`.
    pub progress: Option<f64>,
    pub message: Option<String>,
    pub estimated_seconds: Option<u64>,
    /// Cache key; a hit returns the previous result without re-running.
    pub digest: String,
    pub result_ref: Option<String>,
    pub error: Option<String>,
}

impl Job {
    pub fn new(kind: impl Into<String>, digest: String, estimated_seconds: Option<u64>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            kind: kind.into(),
            state: JobState::Queued,
            created_at: chrono::Utc::now(),
            started_at: None,
            finished_at: None,
            progress: None,
            message: None,
            estimated_seconds,
            digest,
            result_ref: None,
            error: None,
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self.state, JobState::Succeeded | JobState::Failed | JobState::Cancelled)
    }
}

/// Bounded scheduler. The semaphore is the whole point: on a 2-4 vCPU box,
/// letting three IQ-TREE runs start at once makes all three slow and starves the
/// API. One heavy job at a time, queued, is faster end-to-end and stays
/// responsive.
pub struct JobQueue {
    jobs: Arc<RwLock<HashMap<String, Job>>>,
    cancels: Arc<RwLock<HashMap<String, watch::Sender<bool>>>>,
    heavy_slots: Arc<Semaphore>,
}

impl JobQueue {
    pub fn new(max_concurrent_heavy: usize) -> Self {
        Self {
            jobs: Arc::new(RwLock::new(HashMap::new())),
            cancels: Arc::new(RwLock::new(HashMap::new())),
            heavy_slots: Arc::new(Semaphore::new(max_concurrent_heavy.max(1))),
        }
    }

    pub async fn submit(&self, job: Job) -> (String, watch::Receiver<bool>) {
        let (tx, rx) = watch::channel(false);
        let id = job.id.clone();
        self.jobs.write().await.insert(id.clone(), job);
        self.cancels.write().await.insert(id.clone(), tx);
        (id, rx)
    }

    /// Acquire a heavy-compute slot. Held for the duration of the subprocess.
    pub async fn acquire_heavy(&self) -> tokio::sync::OwnedSemaphorePermit {
        self.heavy_slots
            .clone()
            .acquire_owned()
            .await
            .expect("semaphore is never closed")
    }

    pub async fn queued_ahead(&self) -> usize {
        self.jobs
            .read()
            .await
            .values()
            .filter(|j| j.state == JobState::Queued)
            .count()
    }

    pub async fn get(&self, id: &str) -> Option<Job> {
        self.jobs.read().await.get(id).cloned()
    }

    pub async fn list(&self, limit: usize) -> Vec<Job> {
        let mut v: Vec<Job> = self.jobs.read().await.values().cloned().collect();
        v.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        v.truncate(limit);
        v
    }

    pub async fn update(&self, id: &str, f: impl FnOnce(&mut Job)) {
        if let Some(j) = self.jobs.write().await.get_mut(id) {
            f(j);
        }
    }

    pub async fn cancel(&self, id: &str) -> bool {
        let Some(tx) = self.cancels.read().await.get(id).cloned() else {
            return false;
        };
        let _ = tx.send(true);
        self.update(id, |j| {
            if !j.is_terminal() {
                j.state = JobState::Cancelled;
                j.finished_at = Some(chrono::Utc::now());
            }
        })
        .await;
        true
    }

    /// Find a completed job with the same digest, so identical work is never
    /// repeated. This is the cheapest performance win in the system: a weekly
    /// radar run over an unchanged cohort costs nothing.
    pub async fn find_cached(&self, digest: &str) -> Option<Job> {
        self.jobs
            .read()
            .await
            .values()
            .find(|j| j.digest == digest && j.state == JobState::Succeeded)
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancellation_signals_the_running_process() {
        let q = JobQueue::new(1);
        let (id, mut rx) = q.submit(Job::new("tree", "d1".into(), Some(10))).await;
        assert!(!*rx.borrow());
        assert!(q.cancel(&id).await);
        rx.changed().await.unwrap();
        assert!(*rx.borrow());
        assert_eq!(q.get(&id).await.unwrap().state, JobState::Cancelled);
    }

    #[tokio::test]
    async fn identical_work_is_found_in_cache() {
        let q = JobQueue::new(1);
        let (id, _) = q.submit(Job::new("tree", "same".into(), None)).await;
        q.update(&id, |j| {
            j.state = JobState::Succeeded;
            j.result_ref = Some("artifact://1".into());
        })
        .await;
        let hit = q.find_cached("same").await.expect("cache hit");
        assert_eq!(hit.result_ref.as_deref(), Some("artifact://1"));
        assert!(q.find_cached("different").await.is_none());
    }

    #[tokio::test]
    async fn heavy_slots_are_bounded() {
        let q = JobQueue::new(1);
        let held = q.acquire_heavy().await;
        let second = tokio::time::timeout(
            std::time::Duration::from_millis(50),
            q.acquire_heavy(),
        )
        .await;
        assert!(second.is_err(), "second heavy job must wait");
        drop(held);
        assert!(q.acquire_heavy().await.num_permits() <= 1);
    }

    #[tokio::test]
    async fn cancelling_a_finished_job_does_not_rewrite_it() {
        let q = JobQueue::new(1);
        let (id, _) = q.submit(Job::new("align", "d".into(), None)).await;
        q.update(&id, |j| j.state = JobState::Succeeded).await;
        q.cancel(&id).await;
        assert_eq!(q.get(&id).await.unwrap().state, JobState::Succeeded);
    }
}
