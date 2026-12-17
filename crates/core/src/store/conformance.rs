//! Behaviour suite every `Store` backend must pass. Callers supply a fresh, empty store.

use chrono::{DateTime, Duration, TimeZone, Utc};

use super::{
    EventCursor, EventQuery, FieldFilter, HookRun, HookRunQuery, Store, StoreError, Watermark,
};
use crate::event::{ActorKind, ConnectionRef, Event, Level, RepoRef};

fn at(mins: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap() + Duration::minutes(mins)
}

fn event(id: &str, occurred: DateTime<Utc>, alert: bool) -> Event {
    let conn = ConnectionRef {
        id: "c".into(),
        provider: "p".into(),
    };
    let mut e = Event::new(conn, "pr.created", occurred, occurred, "t", "c:pr:1:1").with_id(id);
    e.alert = alert;
    e.level = if alert { Level::Alert } else { Level::Pane };
    e
}

fn ids(v: &[Event]) -> Vec<&str> {
    v.iter().map(|e| e.id.as_str()).collect()
}

pub async fn run(store: &dyn Store) {
    events_dedupe_and_read_back(store).await;
    unviewed_and_mark_viewed(store).await;
    events_since_is_ascending_and_inclusive(store).await;
    watermarks(store).await;
    snapshots(store).await;
    ui_state(store).await;
    prune_removes_only_old_events_and_hook_runs(store).await;
    seq_contract(store).await;
    pane_levels(store).await;
    query_api(store).await;
    events_order_by_occurred_with_cursor_paging(store).await;
    hook_runs_query(store).await;
    hook_last_runs_newest_per_hook(store).await;
}

async fn events_dedupe_and_read_back(store: &dyn Store) {
    let mut e = event("dedupe", at(0), false);
    e.level = Level::Ignore;
    let seq = store.insert_event_if_new(&e).await.unwrap();
    assert!(seq.is_some());
    assert_eq!(store.insert_event_if_new(&e).await.unwrap(), None);
    let mut stored = e;
    stored.seq = seq;
    assert_eq!(store.get_event("dedupe").await.unwrap(), Some(stored));
    assert_eq!(store.get_event("missing").await.unwrap(), None);
}

async fn unviewed_and_mark_viewed(store: &dyn Store) {
    for (id, mins, alert) in [
        ("uv-old", 101, true),
        ("uv-new", 103, true),
        ("uv-mid", 102, true),
        ("uv-quiet", 104, false),
    ] {
        let mut e = event(id, at(mins), alert);
        if id == "uv-quiet" {
            e.level = Level::Ignore;
        }
        assert!(store.insert_event_if_new(&e).await.unwrap().is_some());
    }
    assert_eq!(store.unviewed_count().await.unwrap(), 3);

    let all = store.unviewed(1000).await.unwrap();
    assert_eq!(ids(&all), ["uv-new", "uv-mid", "uv-old"]);
    assert_eq!(ids(&store.unviewed(2).await.unwrap()), ["uv-new", "uv-mid"]);

    store.mark_viewed(&["uv-new".to_string()]).await.unwrap();
    assert_eq!(store.unviewed_count().await.unwrap(), 2);
    assert_eq!(
        ids(&store.unviewed(1000).await.unwrap()),
        ["uv-mid", "uv-old"]
    );
    // A repeat mark is harmless.
    store.mark_viewed(&["uv-new".to_string()]).await.unwrap();
    assert_eq!(store.unviewed_count().await.unwrap(), 2);

    store.mark_all_viewed().await.unwrap();
    assert_eq!(store.unviewed_count().await.unwrap(), 0);
    assert!(store.unviewed(10).await.unwrap().is_empty());
}

async fn events_since_is_ascending_and_inclusive(store: &dyn Store) {
    for (id, mins) in [
        ("es-c", 230),
        ("es-a", 210),
        ("es-b", 220),
        ("es-early", 205),
    ] {
        store
            .insert_event_if_new(&event(id, at(mins), false))
            .await
            .unwrap();
    }
    let got = store.events_since(at(210), 1000).await.unwrap();
    assert_eq!(ids(&got), ["es-a", "es-b", "es-c"]);
    let limited = store.events_since(at(210), 2).await.unwrap();
    assert_eq!(ids(&limited), ["es-a", "es-b"]);
}

async fn watermarks(store: &dyn Store) {
    assert_eq!(store.get_watermark("c:prs").await.unwrap(), None);
    store.set_watermark("c:prs", at(1), at(0)).await.unwrap();
    store.set_watermark("c:prs", at(5), at(4)).await.unwrap();
    assert_eq!(
        store.get_watermark("c:prs").await.unwrap(),
        Some(Watermark {
            last_synced_utc: at(5),
            last_success_utc: at(4)
        })
    );
    assert_eq!(store.get_watermark("c:other").await.unwrap(), None);

    store.set_watermark("c:keep", at(2), at(2)).await.unwrap();
    store.clear_watermark("c:prs").await.unwrap();
    assert_eq!(store.get_watermark("c:prs").await.unwrap(), None);
    store.clear_watermark("c:missing").await.unwrap();
    assert!(store.get_watermark("c:keep").await.unwrap().is_some());
}

async fn snapshots(store: &dyn Store) {
    assert_eq!(store.get_snapshot_json("snap-a").await.unwrap(), None);
    let v = serde_json::json!({ "ids": [1, 2], "name": "x" });
    store.put_snapshot_json("snap-a", v.clone()).await.unwrap();
    assert_eq!(store.get_snapshot_json("snap-a").await.unwrap(), Some(v));
    store
        .put_snapshot_json("snap-a", serde_json::json!(7))
        .await
        .unwrap();
    assert_eq!(store.get_snapshot::<u32>("snap-a").await.unwrap(), Some(7));

    store
        .put_snapshot("snap-b", &vec!["a".to_string()])
        .await
        .unwrap();
    assert_eq!(
        store.get_snapshot::<Vec<String>>("snap-b").await.unwrap(),
        Some(vec!["a".to_string()])
    );
    assert_eq!(store.get_snapshot::<u32>("snap-none").await.unwrap(), None);
}

async fn ui_state(store: &dyn Store) {
    assert_eq!(store.get_ui_state("pinned").await.unwrap(), None);
    store.set_ui_state("pinned", "true").await.unwrap();
    store.set_ui_state("pinned", "false").await.unwrap();
    assert_eq!(
        store.get_ui_state("pinned").await.unwrap().as_deref(),
        Some("false")
    );
}

async fn prune_removes_only_old_events_and_hook_runs(store: &dyn Store) {
    let now = Utc::now();
    store
        .insert_event_if_new(&event("pr-old", now - Duration::days(200), true))
        .await
        .unwrap();
    store
        .insert_event_if_new(&event("pr-recent", now - Duration::days(1), true))
        .await
        .unwrap();
    store
        .set_watermark("pr-w", now - Duration::days(400), now - Duration::days(400))
        .await
        .unwrap();
    store.put_snapshot("pr-snap", &1u32).await.unwrap();
    store.set_ui_state("pr-k", "v").await.unwrap();
    for (name, age) in [("old-run", 200), ("new-run", 1)] {
        store
            .record_hook_run(HookRun {
                hook: name.into(),
                event_id: "e".into(),
                started_utc: now - Duration::days(age),
                finished_utc: Some(now),
                exit_code: Some(0),
                error: None,
                stderr_tail: Some("tail".into()),
            })
            .await
            .unwrap();
    }

    store.prune(180).await.unwrap();

    assert_eq!(store.get_event("pr-old").await.unwrap(), None);
    assert!(store.get_event("pr-recent").await.unwrap().is_some());
    assert!(store.get_watermark("pr-w").await.unwrap().is_some());
    assert_eq!(store.get_snapshot::<u32>("pr-snap").await.unwrap(), Some(1));
    assert_eq!(
        store.get_ui_state("pr-k").await.unwrap().as_deref(),
        Some("v")
    );
}

/// Asserts only ordering and monotonicity, so a backend with seq gaps passes.
async fn seq_contract(store: &dyn Store) {
    let id = store.store_id().await.unwrap();
    assert!(!id.is_empty());
    assert_eq!(store.store_id().await.unwrap(), id);

    let first = store
        .insert_event_if_new(&event("sq-1", at(300), false))
        .await
        .unwrap()
        .unwrap();
    let second = store
        .insert_event_if_new(&event("sq-2", at(299), false))
        .await
        .unwrap()
        .unwrap();
    let third = store
        .insert_event_if_new(&event("sq-3", at(301), false))
        .await
        .unwrap()
        .unwrap();
    assert!(first < second && second < third);
    assert_eq!(
        store
            .insert_event_if_new(&event("sq-2", at(0), false))
            .await
            .unwrap(),
        None
    );

    let after = store.events_after_seq(first, 1000).await.unwrap();
    assert_eq!(ids(&after), ["sq-2", "sq-3"]);
    assert_eq!(
        after.iter().map(|e| e.seq).collect::<Vec<_>>(),
        [Some(second), Some(third)]
    );
    assert_eq!(
        ids(&store.events_after_seq(first, 1).await.unwrap()),
        ["sq-2"]
    );
    assert!(
        store
            .events_after_seq(third, 1000)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.get_event("sq-1").await.unwrap().unwrap().seq,
        Some(first)
    );

    assert!(store.latest_seq().await.unwrap() >= third);
    assert!(store.oldest_seq().await.unwrap().unwrap() <= first);

    // A pruned seq is never handed out again.
    let old = store
        .insert_event_if_new(&event("sq-old", Utc::now() - Duration::days(200), false))
        .await
        .unwrap()
        .unwrap();
    store.prune(180).await.unwrap();
    assert_eq!(store.get_event("sq-old").await.unwrap(), None);
    assert!(store.latest_seq().await.unwrap() >= old);
    let next = store
        .insert_event_if_new(&event("sq-next", at(302), false))
        .await
        .unwrap()
        .unwrap();
    assert!(next > old);
}

async fn pane_levels(store: &dyn Store) {
    store.mark_all_viewed().await.unwrap();
    let alert = event("pl-alert", at(301), true);
    let pane = event("pl-pane", at(302), false);
    let mut ignore = event("pl-ignore", at(303), false);
    ignore.level = Level::Ignore;
    let mut mine = event("pl-me", at(304), false);
    mine.actor.kind = ActorKind::Me;
    for e in [&alert, &pane, &ignore, &mine] {
        assert!(store.insert_event_if_new(e).await.unwrap().is_some());
    }

    // Ignore and Me events are stored and replayable but never listed.
    assert_eq!(
        ids(&store.unviewed(1000).await.unwrap()),
        ["pl-pane", "pl-alert"]
    );
    assert_eq!(store.unviewed_count().await.unwrap(), 1);
    let mine_only = |v: &'_ [Event]| -> Vec<String> {
        v.iter()
            .filter(|e| e.id.starts_with("pl-"))
            .map(|e| e.id.clone())
            .collect()
    };
    let all = ["pl-alert", "pl-pane", "pl-ignore", "pl-me"];
    let since = store.events_since(at(301), 1000).await.unwrap();
    assert_eq!(mine_only(&since), all);
    let after = store.events_after_seq(0, 1000).await.unwrap();
    assert_eq!(mine_only(&after), all);

    store.mark_all_viewed().await.unwrap();
    assert!(store.unviewed(1000).await.unwrap().is_empty());
    assert_eq!(store.unviewed_count().await.unwrap(), 0);
}

fn qevent(id: &str, mins: i64, subject: &str, ty: &str, repo: &str, title: &str) -> Event {
    let mut e = event(id, at(mins), false);
    e.connection.id = "qc".into();
    e.event_type = ty.into();
    e.subject_key = subject.into();
    e.title = title.into();
    e.actor.display_name = "Dana Example".into();
    e.repo = Some(RepoRef {
        id: repo.into(),
        name: repo.into(),
        namespace: None,
    });
    e
}

async fn events_order_by_occurred_with_cursor_paging(store: &dyn Store) {
    // Inserted newest-first-ish: seq order differs from time order, with a tie at 502.
    for (id, mins) in [
        ("o-2", 502),
        ("o-1", 501),
        ("o-3", 503),
        ("o-2b", 502),
        ("o-0", 500),
    ] {
        let e = qevent(id, mins, "os:1", "pr.comment", "r", "t");
        let mut e = e;
        e.connection.id = "oc".into();
        assert!(store.insert_event_if_new(&e).await.unwrap().is_some());
    }
    let q = EventQuery {
        connection: Some("oc".into()),
        ..Default::default()
    };
    let all = store.query_events(&q, None, 100).await.unwrap();
    assert_eq!(ids(&all), ["o-3", "o-2b", "o-2", "o-1", "o-0"]);
    let mut paged = Vec::new();
    let mut cursor: Option<EventCursor> = None;
    loop {
        let page = store.query_events(&q, cursor.as_ref(), 1).await.unwrap();
        let Some(last) = page.last() else { break };
        cursor = Some(EventCursor {
            occurred_utc: last.occurred_utc,
            seq: last.seq.unwrap(),
        });
        paged.extend(page.iter().map(|e| e.id.clone()));
    }
    assert_eq!(paged, ["o-3", "o-2b", "o-2", "o-1", "o-0"]);
    let groups = store.query_subjects(&q, 0, 10).await.unwrap();
    assert_eq!(groups[0].latest.id, "o-3");
    assert_eq!(groups[0].last_utc, at(503));
    // o-0 was inserted last: highest seq, though not the newest-occurred.
    let o0 = all.iter().find(|e| e.id == "o-0").unwrap().seq.unwrap();
    assert_eq!(groups[0].max_seq, o0);
    assert!(o0 > groups[0].latest.seq.unwrap());
    let mut tied = q.clone();
    tied.before_utc = Some(at(503));
    let groups = store.query_subjects(&tied, 0, 10).await.unwrap();
    assert_eq!(groups[0].latest.id, "o-2b");
}

async fn query_api(store: &dyn Store) {
    let mut other = qevent(
        "q-other",
        400,
        "qs:other",
        "pr.created",
        "repo-beta",
        "Other",
    );
    other.connection.id = "qc-other".into();
    let mut ignored = qevent(
        "q-ign",
        405,
        "qs:b",
        "build.failed",
        "repo-alpha",
        "100% done_",
    );
    ignored.level = Level::Ignore;
    for e in [
        qevent(
            "q-a1",
            401,
            "qs:a",
            "pr.created",
            "repo-alpha",
            "Add parser",
        ),
        qevent(
            "q-a2",
            403,
            "qs:a",
            "pr.comment",
            "Repo-Alpha",
            "Review parser",
        ),
        qevent(
            "q-b1",
            402,
            "qs:b",
            "build.succeeded",
            "repo-gamma",
            "Build ok",
        ),
        ignored,
        other,
    ] {
        assert!(store.insert_event_if_new(&e).await.unwrap().is_some());
    }
    let base = EventQuery {
        connection: Some("qc".into()),
        ..Default::default()
    };

    let groups = store.query_subjects(&base, 0, 10).await.unwrap();
    let keys: Vec<_> = groups.iter().map(|g| g.subject_key.as_str()).collect();
    assert_eq!(keys, ["qs:b", "qs:a"]);
    let a = &groups[1];
    assert_eq!((a.count, a.unviewed), (2, 2));
    // The ignore-level event is not pane-listed, so it never counts as unviewed.
    assert_eq!((groups[0].count, groups[0].unviewed), (2, 1));
    assert_eq!((a.first_utc, a.last_utc), (at(401), at(403)));
    assert_eq!(a.latest.id, "q-a2");
    assert!(a.latest.seq.is_some());
    let created_only = EventQuery {
        types: vec!["pr.created".into()],
        ..base.clone()
    };
    let groups = store.query_subjects(&created_only, 0, 10).await.unwrap();
    let a = groups.iter().find(|g| g.subject_key == "qs:a").unwrap();
    assert_eq!((a.count, a.latest.id.as_str()), (1, "q-a1"));
    store.mark_viewed(&["q-a1".to_string()]).await.unwrap();
    let groups = store.query_subjects(&base, 1, 10).await.unwrap();
    assert_eq!(
        (groups[0].subject_key.as_str(), groups[0].unviewed),
        ("qs:a", 1)
    );
    assert_eq!(store.query_subjects(&base, 0, 0).await.unwrap().len(), 1);

    let q = |f: &dyn Fn(&mut EventQuery)| {
        let mut q = base.clone();
        f(&mut q);
        q
    };
    let events = store.query_events(&base, None, 100).await.unwrap();
    assert_eq!(ids(&events), ["q-ign", "q-a2", "q-b1", "q-a1"]);
    let before = EventCursor {
        occurred_utc: events[1].occurred_utc,
        seq: events[1].seq.unwrap(),
    };
    assert_eq!(
        ids(&store.query_events(&base, Some(&before), 100).await.unwrap()),
        ["q-b1", "q-a1"]
    );
    assert_eq!(store.query_events(&base, None, 2).await.unwrap().len(), 2);

    let got = |q: EventQuery| async move {
        ids(&store.query_events(&q, None, 100).await.unwrap()).join(",")
    };
    assert_eq!(
        got(q(&|q| q.subject_key = Some("qs:a".into()))).await,
        "q-a2,q-a1"
    );
    assert_eq!(
        got(q(&|q| {
            q.after_utc = Some(at(402));
            q.before_utc = Some(at(405));
        }))
        .await,
        "q-a2,q-b1"
    );
    assert_eq!(
        got(q(&|q| q.types = vec!["pr.*".into(), "build.failed".into()])).await,
        "q-ign,q-a2,q-a1"
    );
    assert_eq!(
        got(q(&|q| q.types = vec!["pr.created".into()])).await,
        "q-a1"
    );
    assert_eq!(got(q(&|q| q.levels = vec![Level::Ignore])).await, "q-ign");
    assert_eq!(
        got(q(&|q| q.text = Some("PARSER".into()))).await,
        "q-a2,q-a1"
    );
    assert_eq!(
        got(q(&|q| q.text = Some("QS:B".into()))).await,
        "q-ign,q-b1"
    );
    // LIKE metacharacters in the text are literal.
    assert_eq!(
        got(q(&|q| q.text = Some("100% done_".into()))).await,
        "q-ign"
    );
    assert_eq!(got(q(&|q| q.text = Some("%".into()))).await, "q-ign");
    assert_eq!(got(q(&|q| q.text = Some("_".into()))).await, "q-ign");
    assert_eq!(
        got(q(&|q| {
            q.fields = vec![
                FieldFilter {
                    path: "repo.name".into(),
                    value: "REPO-ALPHA".into(),
                },
                FieldFilter {
                    path: "actor.displayName".into(),
                    value: "dana example".into(),
                },
            ];
        }))
        .await,
        "q-ign,q-a2,q-a1"
    );
    assert_eq!(
        got(q(&|q| {
            q.fields = vec![FieldFilter {
                path: "catchUp".into(),
                value: "false".into(),
            }];
            q.unviewed_only = true;
        }))
        .await,
        "q-a2,q-b1"
    );

    let values = store
        .distinct_values(Some("qc"), "repo.name", 10)
        .await
        .unwrap();
    let pairs: Vec<_> = values.iter().map(|v| (v.value.as_str(), v.count)).collect();
    assert_eq!(
        pairs,
        [("repo-alpha", 2), ("Repo-Alpha", 1), ("repo-gamma", 1)]
    );
    assert_eq!(
        store
            .distinct_values(Some("qc"), "repo.name", 1)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(
        store
            .distinct_values(Some("qc"), "pr.title", 10)
            .await
            .unwrap()
            .is_empty()
    );

    for bad in [
        "",
        "a..b",
        "a.",
        ".a",
        "1a",
        "a b",
        "a'); DROP TABLE events;--",
        "a.b.c.d.e.f.g",
    ] {
        assert!(
            matches!(
                store.distinct_values(None, bad, 10).await,
                Err(StoreError::InvalidQuery(_))
            ),
            "{bad}"
        );
    }
    let bad_field = q(&|q| {
        q.fields = vec![FieldFilter {
            path: "a b".into(),
            value: "x".into(),
        }]
    });
    assert!(matches!(
        store.query_events(&bad_field, None, 10).await,
        Err(StoreError::InvalidQuery(_))
    ));
    assert!(matches!(
        store.query_subjects(&bad_field, 0, 10).await,
        Err(StoreError::InvalidQuery(_))
    ));
}

async fn hook_runs_query(store: &dyn Store) {
    for (hook, event, code) in [
        ("hr-a", "hr-e1", Some(0)),
        ("hr-b", "hr-e1", None),
        ("hr-a", "hr-e2", Some(3)),
    ] {
        store
            .record_hook_run(HookRun {
                hook: hook.into(),
                event_id: event.into(),
                started_utc: at(500),
                finished_utc: code.map(|_| at(501)),
                exit_code: code,
                error: code.is_none().then(|| "boom".to_string()),
                stderr_tail: Some("tail".into()),
            })
            .await
            .unwrap();
    }
    let q = |hook: Option<&str>, event: Option<&str>, before: Option<i64>, limit| HookRunQuery {
        hook: hook.map(Into::into),
        event_id: event.map(Into::into),
        before_id: before,
        limit,
    };

    let by_hook = store
        .hook_runs(&q(Some("hr-a"), None, None, 10))
        .await
        .unwrap();
    let got: Vec<_> = by_hook.iter().map(|r| r.event_id.as_str()).collect();
    assert_eq!(got, ["hr-e2", "hr-e1"]);
    assert!(by_hook[0].id > by_hook[1].id);
    let newest = &by_hook[0];
    assert_eq!(newest.hook, "hr-a");
    assert_eq!(newest.started_utc, at(500));
    assert_eq!(newest.finished_utc, Some(at(501)));
    assert_eq!(newest.exit_code, Some(3));
    assert_eq!(newest.error, None);
    assert_eq!(newest.stderr_tail.as_deref(), Some("tail"));

    let by_event = store
        .hook_runs(&q(None, Some("hr-e1"), None, 10))
        .await
        .unwrap();
    assert_eq!(by_event.len(), 2);
    let failed = by_event.iter().find(|r| r.hook == "hr-b").unwrap();
    assert_eq!((failed.finished_utc, failed.exit_code), (None, None));
    assert_eq!(failed.error.as_deref(), Some("boom"));

    let page = store
        .hook_runs(&q(Some("hr-a"), None, Some(newest.id), 10))
        .await
        .unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].event_id, "hr-e1");
    // A zero limit is clamped to one row.
    assert_eq!(
        store
            .hook_runs(&q(Some("hr-a"), None, None, 0))
            .await
            .unwrap()
            .len(),
        1
    );
}

async fn hook_last_runs_newest_per_hook(store: &dyn Store) {
    for (hook, event) in [("hl-b", "hl-e1"), ("hl-a", "hl-e1"), ("hl-b", "hl-e2")] {
        store
            .record_hook_run(HookRun {
                hook: hook.into(),
                event_id: event.into(),
                started_utc: at(600),
                finished_utc: Some(at(601)),
                exit_code: Some(0),
                error: None,
                stderr_tail: None,
            })
            .await
            .unwrap();
    }
    let last = store.hook_last_runs().await.unwrap();
    let ours: Vec<_> = last
        .iter()
        .filter(|r| r.hook.starts_with("hl-"))
        .map(|r| (r.hook.as_str(), r.event_id.as_str()))
        .collect();
    assert_eq!(ours, [("hl-a", "hl-e1"), ("hl-b", "hl-e2")]);
}
