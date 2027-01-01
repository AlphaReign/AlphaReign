//! Counts what an indexer is really sent in one search, and stops it when no more may be sent.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use crate::IndexerError;

tokio::task_local! {
    static METER: Arc<Meter>;
}

#[derive(Default)]
pub(crate) struct Meter {
    /// So many calls may be made. None: any number.
    left: Option<i64>,
    calls: AtomicI64,
    /// A call was left out because none was left.
    cut: AtomicBool,
    /// The indexer said that its limit is reached.
    limit: Mutex<Option<String>>,
}

impl Meter {
    pub fn new(left: Option<i64>) -> Arc<Self> {
        Arc::new(Self { left, ..Self::default() })
    }

    /// Run a search of one indexer, with its calls counted here.
    pub async fn count<T>(self: &Arc<Self>, search: impl Future<Output = T>) -> T {
        METER.scope(self.clone(), search).await
    }

    pub fn calls(&self) -> i64 {
        self.calls.load(Ordering::Relaxed)
    }

    /// What the indexer said when its limit was reached, also when the search went on with what it had.
    pub fn limit(&self) -> Option<String> {
        self.limit.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

/// Before each call to an indexer. False: no more may be sent, and the answer counts as empty. An indexer that said that its
/// limit is reached is not sent another either.
pub(crate) fn may_ask() -> Result<bool, IndexerError> {
    METER
        .try_with(|meter| {
            if let Some(why) = meter.limit() {
                return Err(IndexerError::LimitReached(why));
            }
            if meter.left.is_some_and(|left| meter.calls() >= left) {
                meter.cut.store(true, Ordering::Relaxed);
                return Ok(false);
            }
            meter.calls.fetch_add(1, Ordering::Relaxed);
            Ok(true)
        })
        .unwrap_or(Ok(true))
}

/// Whether a call of this search was left out.
pub(crate) fn was_cut() -> bool {
    METER.try_with(|meter| meter.cut.load(Ordering::Relaxed)).unwrap_or(false)
}

/// The indexer says that its limit is reached.
pub(crate) fn limit_reached(why: String) -> IndexerError {
    let _ = METER.try_with(|meter| *meter.limit.lock().unwrap_or_else(|p| p.into_inner()) = Some(why.clone()));
    IndexerError::LimitReached(why)
}
