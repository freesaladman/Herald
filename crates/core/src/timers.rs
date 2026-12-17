//! Timer runner: fires a transient `timer.fired` event for each enabled `[[timers]]` entry.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

use crate::bus::Bus;
use crate::config::{Config, TimerConfig};
use crate::event::{Actor, ActorKind, ConnectionRef, Event, TimerRef, event_types, ids, subject};
use crate::store::{Store, StoreError};

/// A tick this close to its slot counts as on time rather than missed.
const LATE_GRACE: Duration = Duration::from_secs(60);
/// Longest sleep, so a jump of the wall clock is noticed soon after it happens.
const MAX_SLEEP: Duration = Duration::from_secs(30);

type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

/// Owns the supervisor task, which owns one child task per enabled timer.
pub struct TimerRunner {
    task: JoinHandle<()>,
}

impl TimerRunner {
    pub fn start(
        bus: Arc<Bus>,
        store: Arc<dyn Store>,
        config: watch::Receiver<Arc<Config>>,
        settled: watch::Receiver<bool>,
    ) -> TimerRunner {
        Self::start_with_clock(bus, store, config, settled, Arc::new(Utc::now))
    }

    fn start_with_clock(
        bus: Arc<Bus>,
        store: Arc<dyn Store>,
        config: watch::Receiver<Arc<Config>>,
        settled: watch::Receiver<bool>,
        clock: Clock,
    ) -> TimerRunner {
        let env = Env {
            bus,
            store,
            settled,
            clock,
        };
        TimerRunner {
            task: tokio::spawn(supervise(env, config)),
        }
    }

    pub async fn shutdown(self) {
        self.task.abort();
        let _ = self.task.await;
    }
}

#[derive(Clone)]
struct Env {
    bus: Arc<Bus>,
    store: Arc<dyn Store>,
    settled: watch::Receiver<bool>,
    clock: Clock,
}

/// Dropping the returned set aborts every child, so aborting the supervisor stops them all.
fn spawn_children(env: &Env, timers: &[TimerConfig]) -> JoinSet<()> {
    let mut set = JoinSet::new();
    for t in timers.iter().filter(|t| t.enabled) {
        let every = t
            .interval()
            .and_then(|d| TimeDelta::from_std(d).ok())
            .filter(|d| *d > TimeDelta::zero());
        let Some(every) = every else {
            tracing::warn!(timer = %t.name, "timer has no valid interval; not started");
            continue;
        };
        set.spawn(run_timer(env.clone(), t.clone(), every));
    }
    set
}

async fn supervise(env: Env, mut config: watch::Receiver<Arc<Config>>) {
    let mut current = config.borrow_and_update().timers.clone();
    let mut children = spawn_children(&env, &current);
    loop {
        if config.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
        let next = config.borrow_and_update().timers.clone();
        if next != current {
            children.abort_all();
            while children.join_next().await.is_some() {}
            children = spawn_children(&env, &next);
            current = next;
        }
    }
}

/// The latest slot `<= now` on the grid `next_due + k * every`, and `k`.
/// Requires `now >= next_due`.
fn latest_slot(
    next_due: DateTime<Utc>,
    every: TimeDelta,
    now: DateTime<Utc>,
) -> (DateTime<Utc>, i64) {
    let step = every.num_milliseconds().max(1);
    let k = (now - next_due).num_milliseconds() / step;
    (next_due + TimeDelta::milliseconds(step * k), k)
}

fn anchor_key(name: &str) -> String {
    format!("timer.last:{name}")
}

async fn persist_anchor(store: &dyn Store, name: &str, slot: DateTime<Utc>) {
    let value = slot.to_rfc3339_opts(SecondsFormat::Millis, true);
    if let Err(e) = store.set_ui_state(&anchor_key(name), &value).await {
        tracing::warn!(timer = %name, error = %e, "failed to persist timer anchor");
    }
}

/// `Ok(None)` means no usable anchor (absent or unparseable); `Err` means the store could not be read.
async fn read_anchor(store: &dyn Store, name: &str) -> Result<Option<DateTime<Utc>>, StoreError> {
    let Some(v) = store.get_ui_state(&anchor_key(name)).await? else {
        return Ok(None);
    };
    match DateTime::parse_from_rfc3339(&v) {
        Ok(t) => Ok(Some(t.with_timezone(&Utc))),
        Err(e) => {
            tracing::warn!(timer = %name, error = %e, "unreadable timer anchor; starting a new phase");
            Ok(None)
        }
    }
}

fn system_actor() -> Actor {
    Actor {
        kind: ActorKind::System,
        id: String::new(),
        display_name: "Herald".into(),
        unique_name: None,
    }
}

fn tick_event(timer: &TimerConfig, slot: DateTime<Utc>, now: DateTime<Utc>, late: bool) -> Event {
    let mut e = Event::new(
        ConnectionRef {
            id: subject::APP.into(),
            provider: subject::APP.into(),
        },
        event_types::TIMER_FIRED,
        slot,
        now,
        format!("Timer {}", timer.name),
        subject::timer(&timer.name),
    )
    .with_id(ids::timer(&timer.name, slot));
    e.timer = Some(TimerRef {
        name: timer.name.clone(),
        every: timer.every.clone(),
        late,
    });
    e.catch_up = false;
    e.actor = system_actor();
    e
}

async fn run_timer(mut env: Env, timer: TimerConfig, every: TimeDelta) {
    let store = env.store.clone();
    let mut next_due = {
        let now = (env.clock)();
        match read_anchor(&*store, &timer.name).await {
            Ok(Some(last)) => last + every,
            Ok(None) => {
                persist_anchor(&*store, &timer.name, now).await;
                now + every
            }
            Err(e) => {
                // Do not overwrite the stored anchor now; the first tick persists the new grid.
                tracing::warn!(timer = %timer.name, error = %e, "failed to read timer anchor");
                now + every
            }
        }
    };
    let grace = every.min(TimeDelta::from_std(LATE_GRACE).unwrap_or(every));
    let max_sleep = TimeDelta::from_std(MAX_SLEEP).unwrap_or(every);
    loop {
        let now = (env.clock)();
        if next_due - now > every {
            // Clock moved backwards.
            persist_anchor(&*store, &timer.name, now).await;
            next_due = now + every;
            continue;
        }
        if now < next_due {
            let wait = (next_due - now).min(max_sleep);
            tokio::time::sleep(wait.to_std().unwrap_or(Duration::from_secs(1))).await;
            continue;
        }
        let on_time = now - next_due <= grace;
        let (mut slot, missed) = latest_slot(next_due, every, now);
        if !on_time && !timer.fire_on_wake {
            tracing::info!(timer = %timer.name, missed = missed + 1, "timer slot missed; skipped");
            persist_anchor(&*store, &timer.name, slot).await;
            next_due = slot + every;
            continue;
        }
        let mut fired_at = now;
        if !*env.settled.borrow() {
            // A closed channel means the scheduler is gone; nothing left to wait for.
            let _ = env.settled.wait_for(|v| *v).await;
            fired_at = (env.clock)();
            slot = latest_slot(next_due, every, fired_at.max(next_due)).0;
        }
        persist_anchor(&*store, &timer.name, slot).await;
        next_due = slot + every;
        env.bus
            .publish_transient(tick_event(&timer, slot, fired_at, !on_time));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::Classifier;
    use crate::event::ActorKind;
    use crate::local_repos::LocalIndex;
    use crate::store::SqliteStore;
    use crate::store::{
        EventCursor, EventQuery, HookRun, HookRunQuery, HookRunRecord, SubjectGroup, ValueCount,
        Watermark,
    };
    use futures_util::future::BoxFuture;
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::broadcast;
    use tokio::time::Instant;

    fn base() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2030-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn secs(n: i64) -> TimeDelta {
        TimeDelta::seconds(n)
    }

    fn timer(name: &str, every: &str, fire_on_wake: bool) -> TimerConfig {
        TimerConfig {
            name: name.into(),
            every: every.into(),
            enabled: true,
            fire_on_wake,
        }
    }

    fn config_with(timers: Vec<TimerConfig>) -> Arc<Config> {
        let mut c = Config::from_toml_str(Config::default_toml()).unwrap();
        c.timers = timers;
        Arc::new(c)
    }

    /// Delegates to `inner`, but delays `set_ui_state`, counts its calls, and can fail `get_ui_state`.
    struct Probe {
        inner: Arc<SqliteStore>,
        set_delay: Duration,
        fail_get: bool,
        sets: AtomicUsize,
    }

    impl Probe {
        fn new(inner: Arc<SqliteStore>, set_delay: Duration, fail_get: bool) -> Arc<Probe> {
            Arc::new(Probe {
                inner,
                set_delay,
                fail_get,
                sets: AtomicUsize::new(0),
            })
        }
    }

    impl Store for Probe {
        fn insert_event_if_new<'a>(
            &'a self,
            e: &'a Event,
        ) -> BoxFuture<'a, Result<Option<u64>, StoreError>> {
            self.inner.insert_event_if_new(e)
        }
        fn get_event<'a>(
            &'a self,
            id: &'a str,
        ) -> BoxFuture<'a, Result<Option<Event>, StoreError>> {
            self.inner.get_event(id)
        }
        fn unviewed<'a>(&'a self, limit: u32) -> BoxFuture<'a, Result<Vec<Event>, StoreError>> {
            self.inner.unviewed(limit)
        }
        fn unviewed_count<'a>(&'a self) -> BoxFuture<'a, Result<u32, StoreError>> {
            self.inner.unviewed_count()
        }
        fn mark_viewed<'a>(&'a self, ids: &'a [String]) -> BoxFuture<'a, Result<(), StoreError>> {
            self.inner.mark_viewed(ids)
        }
        fn mark_all_viewed<'a>(&'a self) -> BoxFuture<'a, Result<(), StoreError>> {
            self.inner.mark_all_viewed()
        }
        fn events_since<'a>(
            &'a self,
            since: DateTime<Utc>,
            limit: u32,
        ) -> BoxFuture<'a, Result<Vec<Event>, StoreError>> {
            self.inner.events_since(since, limit)
        }
        fn get_watermark<'a>(
            &'a self,
            key: &'a str,
        ) -> BoxFuture<'a, Result<Option<Watermark>, StoreError>> {
            self.inner.get_watermark(key)
        }
        fn set_watermark<'a>(
            &'a self,
            key: &'a str,
            synced: DateTime<Utc>,
            success: DateTime<Utc>,
        ) -> BoxFuture<'a, Result<(), StoreError>> {
            self.inner.set_watermark(key, synced, success)
        }
        fn clear_watermark<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), StoreError>> {
            self.inner.clear_watermark(key)
        }
        fn get_snapshot_json<'a>(
            &'a self,
            key: &'a str,
        ) -> BoxFuture<'a, Result<Option<serde_json::Value>, StoreError>> {
            self.inner.get_snapshot_json(key)
        }
        fn put_snapshot_json<'a>(
            &'a self,
            key: &'a str,
            value: serde_json::Value,
        ) -> BoxFuture<'a, Result<(), StoreError>> {
            self.inner.put_snapshot_json(key, value)
        }
        fn record_hook_run<'a>(&'a self, run: HookRun) -> BoxFuture<'a, Result<(), StoreError>> {
            self.inner.record_hook_run(run)
        }
        fn get_ui_state<'a>(
            &'a self,
            key: &'a str,
        ) -> BoxFuture<'a, Result<Option<String>, StoreError>> {
            if self.fail_get {
                return Box::pin(async {
                    Err(StoreError::Backend("injected read failure".into()))
                });
            }
            self.inner.get_ui_state(key)
        }
        fn set_ui_state<'a>(
            &'a self,
            key: &'a str,
            value: &'a str,
        ) -> BoxFuture<'a, Result<(), StoreError>> {
            Box::pin(async move {
                self.sets.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(self.set_delay).await;
                self.inner.set_ui_state(key, value).await
            })
        }
        fn prune<'a>(&'a self, older_than_days: u32) -> BoxFuture<'a, Result<(), StoreError>> {
            self.inner.prune(older_than_days)
        }
        fn events_after_seq<'a>(
            &'a self,
            after: u64,
            limit: u32,
        ) -> BoxFuture<'a, Result<Vec<Event>, StoreError>> {
            self.inner.events_after_seq(after, limit)
        }
        fn latest_seq<'a>(&'a self) -> BoxFuture<'a, Result<u64, StoreError>> {
            self.inner.latest_seq()
        }
        fn oldest_seq<'a>(&'a self) -> BoxFuture<'a, Result<Option<u64>, StoreError>> {
            self.inner.oldest_seq()
        }
        fn query_subjects<'a>(
            &'a self,
            query: &'a EventQuery,
            offset: u32,
            limit: u32,
        ) -> BoxFuture<'a, Result<Vec<SubjectGroup>, StoreError>> {
            self.inner.query_subjects(query, offset, limit)
        }
        fn query_events<'a>(
            &'a self,
            query: &'a EventQuery,
            before: Option<&'a EventCursor>,
            limit: u32,
        ) -> BoxFuture<'a, Result<Vec<Event>, StoreError>> {
            self.inner.query_events(query, before, limit)
        }
        fn distinct_values<'a>(
            &'a self,
            connection: Option<&'a str>,
            path: &'a str,
            limit: u32,
        ) -> BoxFuture<'a, Result<Vec<ValueCount>, StoreError>> {
            self.inner.distinct_values(connection, path, limit)
        }
        fn hook_runs<'a>(
            &'a self,
            query: &'a HookRunQuery,
        ) -> BoxFuture<'a, Result<Vec<HookRunRecord>, StoreError>> {
            self.inner.hook_runs(query)
        }
        fn hook_last_runs<'a>(&'a self) -> BoxFuture<'a, Result<Vec<HookRunRecord>, StoreError>> {
            self.inner.hook_last_runs()
        }
        fn store_id<'a>(&'a self) -> BoxFuture<'a, Result<String, StoreError>> {
            self.inner.store_id()
        }
    }

    struct Harness {
        store: Arc<SqliteStore>,
        rx: broadcast::Receiver<Arc<Event>>,
        config: watch::Sender<Arc<Config>>,
        settled: watch::Sender<bool>,
        jump: Arc<Mutex<TimeDelta>>,
        runner: TimerRunner,
    }

    impl Harness {
        fn new(timers: Vec<TimerConfig>, settled: bool) -> Harness {
            let store = Arc::new(SqliteStore::open_in_memory().unwrap());
            Self::with_store(store, timers, settled)
        }

        fn with_store(store: Arc<SqliteStore>, timers: Vec<TimerConfig>, settled: bool) -> Harness {
            let dyn_store: Arc<dyn Store> = store.clone();
            Self::with_stores(store, dyn_store, timers, settled)
        }

        /// `store` is the handle the test reads; `dyn_store` is what the runner and bus use.
        fn with_stores(
            store: Arc<SqliteStore>,
            dyn_store: Arc<dyn Store>,
            timers: Vec<TimerConfig>,
            settled: bool,
        ) -> Harness {
            let cfg = config_with(timers);
            let bus = Arc::new(Bus::new(
                dyn_store.clone(),
                Classifier::new(&cfg, &BTreeMap::new()),
                LocalIndex::empty(),
            ));
            let rx = bus.subscribe();
            let (config, config_rx) = watch::channel(cfg);
            let (settled_tx, settled_rx) = watch::channel(settled);
            let jump = Arc::new(Mutex::new(TimeDelta::zero()));
            let start = Instant::now();
            let clock: Clock = {
                let jump = jump.clone();
                Arc::new(move || {
                    let elapsed = TimeDelta::from_std(start.elapsed()).unwrap();
                    base() + elapsed + *jump.lock().unwrap()
                })
            };
            let runner =
                TimerRunner::start_with_clock(bus, dyn_store, config_rx, settled_rx, clock);
            Harness {
                store,
                rx,
                config,
                settled: settled_tx,
                jump,
                runner,
            }
        }

        fn jump_by(&self, d: TimeDelta) {
            *self.jump.lock().unwrap() += d;
        }

        async fn next(&mut self) -> Arc<Event> {
            tokio::time::timeout(Duration::from_secs(3600), self.rx.recv())
                .await
                .expect("a tick")
                .unwrap()
        }

        async fn advance(&self, n: u64) {
            tokio::time::sleep(Duration::from_secs(n)).await;
        }

        fn quiet(&mut self) -> bool {
            self.rx.try_recv().is_err()
        }

        async fn anchor(&self, name: &str) -> DateTime<Utc> {
            let v = self
                .store
                .get_ui_state(&format!("timer.last:{name}"))
                .await
                .unwrap()
                .unwrap();
            DateTime::parse_from_rfc3339(&v)
                .unwrap()
                .with_timezone(&Utc)
        }
    }

    fn occurred_secs(e: &Arc<Event>) -> i64 {
        (e.occurred_utc - base()).num_seconds()
    }

    #[test]
    fn latest_slot_stays_on_the_grid() {
        let due = base() + secs(60);
        assert_eq!(latest_slot(due, secs(60), due), (due, 0));
        assert_eq!(latest_slot(due, secs(60), due + secs(59)), (due, 0));
        assert_eq!(
            latest_slot(due, secs(60), due + secs(60)),
            (due + secs(60), 1)
        );
        assert_eq!(
            latest_slot(due, secs(60), due + secs(605)),
            (due + secs(600), 10)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn first_tick_is_one_interval_after_start_then_on_the_grid() {
        let mut h = Harness::new(vec![timer("nightly-sync", "1m", false)], true);
        let first = h.next().await;
        assert_eq!(occurred_secs(&first), 60);
        assert_eq!(first.event_type, event_types::TIMER_FIRED);
        assert_eq!(first.id, ids::timer("nightly-sync", base() + secs(60)));
        assert_eq!(first.actor.kind, ActorKind::System);
        assert_eq!(first.actor.display_name, "Herald");
        assert!(first.seq.is_none());
        assert!(!first.alert);
        let t = first.timer.clone().unwrap();
        assert_eq!(t.name, "nightly-sync");
        assert_eq!(t.every, "1m");
        assert!(!t.late);
        assert_eq!(occurred_secs(&h.next().await), 120);
        assert_eq!(occurred_secs(&h.next().await), 180);
        h.runner.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn resumes_from_the_stored_anchor() {
        let store = Arc::new(SqliteStore::open_in_memory().unwrap());
        let anchor = (base() - secs(30)).to_rfc3339_opts(SecondsFormat::Millis, true);
        store.set_ui_state("timer.last:a", &anchor).await.unwrap();
        let mut h = Harness::with_store(store, vec![timer("a", "1m", false)], true);
        assert_eq!(occurred_secs(&h.next().await), 30);
        h.runner.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn missed_slots_are_skipped_and_the_phase_is_kept() {
        let mut h = Harness::new(vec![timer("a", "1m", false)], true);
        h.advance(5).await;
        h.jump_by(secs(610));
        let e = h.next().await;
        assert_eq!(occurred_secs(&e), 660);
        assert!(!e.timer.as_ref().unwrap().late);
        assert_eq!(occurred_secs(&h.next().await), 720);
        h.runner.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn fire_on_wake_fires_one_late_tick_for_the_latest_slot() {
        let mut h = Harness::new(vec![timer("a", "1m", true)], true);
        h.advance(5).await;
        h.jump_by(secs(610));
        let e = h.next().await;
        assert_eq!(occurred_secs(&e), 600);
        assert!(e.timer.as_ref().unwrap().late);
        let after = h.next().await;
        assert_eq!(occurred_secs(&after), 660);
        assert!(!after.timer.as_ref().unwrap().late);
        h.runner.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_fires_before_settled_and_a_long_hold_yields_one_tick() {
        let mut h = Harness::new(vec![timer("a", "1m", true)], false);
        h.advance(300).await;
        assert!(h.quiet());
        h.settled.send_replace(true);
        let e = h.next().await;
        assert_eq!(occurred_secs(&e), 300);
        assert!(!e.timer.as_ref().unwrap().late);
        h.advance(1).await;
        assert!(h.quiet());
        assert_eq!(occurred_secs(&h.next().await), 360);
        h.runner.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_skipped_slot_does_not_wait_for_settled() {
        let h = Harness::new(vec![timer("a", "1m", false)], false);
        h.advance(5).await;
        h.jump_by(secs(610));
        h.advance(40).await;
        assert_eq!(h.anchor("a").await, base() + secs(600));
        h.runner.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn disabled_timer_never_fires() {
        let mut t = timer("a", "1m", false);
        t.enabled = false;
        let mut h = Harness::new(vec![t], true);
        h.advance(600).await;
        assert!(h.quiet());
        h.runner.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn reload_with_a_changed_list_restarts_with_the_new_interval() {
        let mut h = Harness::new(vec![timer("a", "1m", false)], true);
        h.advance(10).await;
        h.config
            .send_replace(config_with(vec![timer("a", "2m", false)]));
        let e = h.next().await;
        assert_eq!(occurred_secs(&e), 120);
        assert_eq!(e.timer.as_ref().unwrap().every, "2m");
        h.runner.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn reload_before_the_first_slot_keeps_the_original_due_time() {
        let mut h = Harness::new(vec![timer("a", "5m", false)], true);
        h.advance(10).await;
        h.config.send_replace(config_with(vec![
            timer("a", "5m", false),
            timer("b", "1m", false),
        ]));
        h.advance(10).await;
        h.config.send_replace(config_with(vec![
            timer("a", "5m", false),
            timer("b", "1m", false),
            timer("c", "5m", false),
        ]));
        let e = h.next().await;
        assert_eq!(e.timer.as_ref().unwrap().name, "b");
        assert_eq!(occurred_secs(&e), 70);
        h.runner.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn unchanged_timers_do_not_restart_the_children() {
        let mut h = Harness::new(vec![timer("a", "1m", false)], true);
        h.advance(10).await;
        // A restart would read this far-future anchor and rebase the phase.
        let far = (base() + secs(1000)).to_rfc3339_opts(SecondsFormat::Millis, true);
        h.store.set_ui_state("timer.last:a", &far).await.unwrap();
        h.config
            .send_replace(config_with(vec![timer("a", "1m", false)]));
        assert_eq!(occurred_secs(&h.next().await), 60);
        h.runner.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn anchor_is_written_and_ticks_are_not_persisted() {
        let sqlite = Arc::new(SqliteStore::open_in_memory().unwrap());
        // The slow write makes a publish-before-persist ordering visible at receive time.
        let probe = Probe::new(sqlite.clone(), Duration::from_secs(5), false);
        let mut h = Harness::with_stores(sqlite, probe, vec![timer("a", "1m", false)], true);
        let e = h.next().await;
        assert_eq!(h.anchor("a").await, e.occurred_utc);
        let stored = h.store.events_since(base(), 100).await.unwrap();
        assert!(stored.is_empty());
        h.runner.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn clock_moving_backwards_rebases_the_phase_on_the_new_now() {
        let mut h = Harness::new(vec![timer("a", "1m", false)], true);
        assert_eq!(occurred_secs(&h.next().await), 60);
        h.jump_by(-secs(600));
        // The sleeping runner notices the jump at its next wake (MAX_SLEEP).
        h.advance(31).await;
        let now = base() + secs(90 - 600);
        assert!(h.quiet());
        assert_eq!(h.anchor("a").await, now);
        let e = h.next().await;
        assert_eq!(e.occurred_utc, now + secs(60));
        assert!(!e.timer.as_ref().unwrap().late);
        h.runner.shutdown().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_store_read_error_does_not_overwrite_the_anchor() {
        let sqlite = Arc::new(SqliteStore::open_in_memory().unwrap());
        let probe = Probe::new(sqlite.clone(), Duration::ZERO, true);
        let mut h =
            Harness::with_stores(sqlite, probe.clone(), vec![timer("a", "1m", false)], true);
        h.advance(30).await;
        assert_eq!(probe.sets.load(Ordering::SeqCst), 0);
        assert_eq!(occurred_secs(&h.next().await), 60);
        h.runner.shutdown().await;
    }
}
