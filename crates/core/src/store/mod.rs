//! Persistence for events, watermarks, provider snapshots, hook runs and UI state.

use chrono::{DateTime, Utc};
use futures_util::future::BoxFuture;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::event::{Event, Level};

#[cfg(any(test, feature = "testing"))]
pub mod conformance;
mod sqlite;

pub use sqlite::SqliteStore;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("store backend error: {0}")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("store json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("store lock poisoned")]
    Poisoned,
    #[error(
        "database schema version {found} is newer than this build supports ({supported}); upgrade Herald"
    )]
    SchemaTooNew { found: i64, supported: i64 },
    #[error(
        "this database predates event sequence numbers; open the Herald app once to upgrade it"
    )]
    NeedsUpgrade,
    #[error("invalid query: {0}")]
    InvalidQuery(String),
}

pub type Result<T> = std::result::Result<T, StoreError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Watermark {
    pub last_synced_utc: DateTime<Utc>,
    pub last_success_utc: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HookRun {
    pub hook: String,
    pub event_id: String,
    pub started_utc: DateTime<Utc>,
    pub finished_utc: Option<DateTime<Utc>>,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    pub stderr_tail: Option<String>,
}

/// A stored hook run, as read back by `Store::hook_runs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HookRunRecord {
    pub id: i64,
    pub hook: String,
    pub event_id: String,
    pub started_utc: DateTime<Utc>,
    pub finished_utc: Option<DateTime<Utc>>,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    pub stderr_tail: Option<String>,
}

/// Filter for `Store::hook_runs`. Empty fields match everything.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HookRunQuery {
    pub hook: Option<String>,
    pub event_id: Option<String>,
    /// Only runs with `id < before_id`.
    pub before_id: Option<i64>,
    pub limit: u32,
}

/// Filter for `Store::query_subjects`, `query_events`. Empty or None fields match everything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EventQuery {
    /// Exact connection id.
    pub connection: Option<String>,
    /// Exact subject key.
    pub subject_key: Option<String>,
    /// `occurred_utc >= after_utc`.
    pub after_utc: Option<DateTime<Utc>>,
    /// `occurred_utc < before_utc`.
    pub before_utc: Option<DateTime<Utc>>,
    /// Event types, OR-ed. `*` is the only wildcard (any run of characters).
    pub types: Vec<String>,
    /// OR-ed.
    pub levels: Vec<Level>,
    /// Case-insensitive substring over title, subtitle, actor display name and subject key.
    pub text: Option<String>,
    /// AND-ed.
    pub fields: Vec<FieldFilter>,
    pub unviewed_only: bool,
}

/// Position in `query_events` order: events strictly older than this (or equal time, lower seq).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventCursor {
    pub occurred_utc: DateTime<Utc>,
    pub seq: u64,
}

/// Dotted camelCase path into the event JSON (`repo.name`, `actor.displayName`); matches by
/// case-insensitive equality of the value as text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldFilter {
    pub path: String,
    pub value: String,
}

/// Matching events of one subject.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubjectGroup {
    pub subject_key: String,
    pub count: u32,
    pub unviewed: u32,
    pub first_utc: DateTime<Utc>,
    pub last_utc: DateTime<Utc>,
    /// Highest seq among the group's matching events (the UI uses it to detect new events).
    pub max_seq: u64,
    /// The matching event with the newest `occurred_utc` (highest seq on a tie).
    pub latest: Event,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValueCount {
    pub value: String,
    pub count: u32,
}

/// Backend-neutral store. Implementations must pass `conformance::run`.
///
/// Event sequence numbers (`Event.seq`): assigned when an event is inserted, strictly increasing,
/// and never reused, including after `prune`. Events become visible to readers in increasing seq
/// order (a lower seq never appears after a higher one), so a client that has seen seq N has seen
/// every surviving event up to N. Seqs may have gaps; clients must not assume density.
/// `Event.seq` is set only by reads, from the store's own column.
pub trait Store: Send + Sync + 'static {
    /// Resolves to the new event's seq, or None when an event with the same id already exists.
    fn insert_event_if_new<'a>(&'a self, e: &'a Event) -> BoxFuture<'a, Result<Option<u64>>>;
    fn get_event<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<Option<Event>>>;
    /// Pane-listed events not yet viewed, newest first.
    fn unviewed<'a>(&'a self, limit: u32) -> BoxFuture<'a, Result<Vec<Event>>>;
    /// Alerting events not yet viewed.
    fn unviewed_count<'a>(&'a self) -> BoxFuture<'a, Result<u32>>;
    fn mark_viewed<'a>(&'a self, ids: &'a [String]) -> BoxFuture<'a, Result<()>>;
    fn mark_all_viewed<'a>(&'a self) -> BoxFuture<'a, Result<()>>;
    /// Events with `occurred_utc >= since`, oldest first.
    fn events_since<'a>(
        &'a self,
        since: DateTime<Utc>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Vec<Event>>>;
    fn get_watermark<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<Watermark>>>;
    fn set_watermark<'a>(
        &'a self,
        key: &'a str,
        synced: DateTime<Utc>,
        success: DateTime<Utc>,
    ) -> BoxFuture<'a, Result<()>>;
    /// Removes the watermark so the next `get_watermark` is `None`; a missing key is Ok.
    fn clear_watermark<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<()>>;
    fn get_snapshot_json<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<serde_json::Value>>>;
    fn put_snapshot_json<'a>(
        &'a self,
        key: &'a str,
        value: serde_json::Value,
    ) -> BoxFuture<'a, Result<()>>;
    fn record_hook_run<'a>(&'a self, run: HookRun) -> BoxFuture<'a, Result<()>>;
    fn get_ui_state<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>>>;
    fn set_ui_state<'a>(&'a self, key: &'a str, value: &'a str) -> BoxFuture<'a, Result<()>>;
    /// Deletes events (by `occurred_utc`) and hook runs (by `started_utc`) older than the
    /// cutoff. Watermarks, snapshots and UI state are never pruned.
    fn prune<'a>(&'a self, older_than_days: u32) -> BoxFuture<'a, Result<()>>;
    /// Events with `seq > after`, ascending by seq. The seq methods below return
    /// `StoreError::NeedsUpgrade` on a database that has no seq column yet (a read-only open of
    /// an older database).
    fn events_after_seq<'a>(&'a self, after: u64, limit: u32) -> BoxFuture<'a, Result<Vec<Event>>>;
    /// The highest seq ever assigned, 0 when no event was ever inserted. Not lowered by `prune`.
    fn latest_seq<'a>(&'a self) -> BoxFuture<'a, Result<u64>>;
    /// The lowest seq still stored, None when there are no events.
    fn oldest_seq<'a>(&'a self) -> BoxFuture<'a, Result<Option<u64>>>;
    /// Subjects with matching events, by last matching event time desc then subject key.
    /// Needs seq: `NeedsUpgrade` on an old database. Limit is clamped to 1..=500.
    fn query_subjects<'a>(
        &'a self,
        query: &'a EventQuery,
        offset: u32,
        limit: u32,
    ) -> BoxFuture<'a, Result<Vec<SubjectGroup>>>;
    /// Matching events, newest `occurred_utc` first (seq desc on a tie), strictly after `before` in
    /// that order. Needs seq. Limit is clamped to 1..=500.
    fn query_events<'a>(
        &'a self,
        query: &'a EventQuery,
        before: Option<&'a EventCursor>,
        limit: u32,
    ) -> BoxFuture<'a, Result<Vec<Event>>>;
    /// Non-null values at a dotted camelCase event JSON path with their counts, by count desc then
    /// value. Limit is clamped to 1..=500; a malformed path is `InvalidQuery`.
    fn distinct_values<'a>(
        &'a self,
        connection: Option<&'a str>,
        path: &'a str,
        limit: u32,
    ) -> BoxFuture<'a, Result<Vec<ValueCount>>>;
    /// Hook runs, newest id first, with `id < before_id`. Limit is clamped to 1..=500.
    fn hook_runs<'a>(
        &'a self,
        query: &'a HookRunQuery,
    ) -> BoxFuture<'a, Result<Vec<HookRunRecord>>>;
    /// The newest run (highest id) of each hook, ordered by hook name.
    fn hook_last_runs<'a>(&'a self) -> BoxFuture<'a, Result<Vec<HookRunRecord>>>;
    /// Identifies this store instance; stable across opens, so a client can detect a replaced store.
    fn store_id<'a>(&'a self) -> BoxFuture<'a, Result<String>>;
}

impl dyn Store {
    pub async fn get_snapshot<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        self.get_snapshot_json(key)
            .await?
            .map(|v| Ok(serde_json::from_value(v)?))
            .transpose()
    }

    pub async fn put_snapshot<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        self.put_snapshot_json(key, serde_json::to_value(value)?)
            .await
    }
}
