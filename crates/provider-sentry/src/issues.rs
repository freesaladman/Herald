//! Fast-tier source: new and regressed issues.

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use futures_util::future::BoxFuture;
use herald_core::event::{Actor, ActorKind, Event, IssueRef, event_types, ids, subject};
use herald_core::provider::{PollOutcome, ProviderError, Source, SyncContext, Tier};
use serde::{Deserialize, Serialize};

use crate::client::{Issue, IssueQuery, IssueSort, IssueWindow};
use crate::connection::{ResolvedProjects, SentryShared};

const SNAPSHOT_REGRESSED: &str = "issues:regressed";
/// Sentry ingests events with a delay, so the window reaches back past the watermark.
const WINDOW_OVERLAP: Duration = Duration::minutes(10);
const REGRESSED_PERIOD: &str = "14d";

pub struct IssuesSource {
    shared: Arc<SentryShared>,
}

/// The regressed set seen at the last poll.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RegressedSnapshot {
    issues: Vec<RegressedEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegressedEntry {
    id: String,
    since_utc: DateTime<Utc>,
}

/// An issue with the timestamps every emitted event needs.
struct Dated {
    issue: Issue,
    first: DateTime<Utc>,
    last: DateTime<Utc>,
}

/// What differs between the two event kinds.
struct Times {
    occurred: DateTime<Utc>,
    inferred: bool,
}

/// Start of the poll window: watermark minus the overlap, never older than the lookback.
fn window_start(ctx: &SyncContext) -> DateTime<Utc> {
    let floor = ctx.server_now - Duration::days(ctx.config.polling.max_lookback_days);
    match ctx.watermark {
        Some(w) => (w - WINDOW_OVERLAP).max(floor),
        None => floor,
    }
}

fn dated(issue: Issue) -> Option<Dated> {
    match (issue.first_seen, issue.last_seen) {
        (Some(first), Some(last)) => Some(Dated { issue, first, last }),
        _ => {
            tracing::warn!(issue = %issue.id, "skipping issue without firstSeen or lastSeen");
            None
        }
    }
}

impl IssuesSource {
    pub fn new(shared: Arc<SentryShared>) -> Self {
        Self { shared }
    }

    fn query(
        &self,
        text: String,
        project_ids: &[String],
        window: IssueWindow,
        sort: IssueSort,
    ) -> IssueQuery {
        IssueQuery {
            query: text,
            project_ids: project_ids.to_vec(),
            environments: self.shared.environments.clone(),
            window,
            sort,
        }
    }

    fn event(&self, ctx: &SyncContext, event_type: &str, d: &Dated, times: Times) -> Event {
        let issue = &d.issue;
        let mut e = Event::new(
            ctx.connection.clone(),
            event_type,
            times.occurred,
            ctx.server_now,
            issue.title.clone(),
            subject::issue(&ctx.connection.id, &issue.id),
        );
        e.inferred = times.inferred;
        e.catch_up = ctx.catch_up;
        e.actor = Actor {
            kind: ActorKind::System,
            id: String::new(),
            display_name: "Sentry".into(),
            unique_name: None,
        };
        e.subtitle = issue.culprit.clone();
        e.url = Some(issue.permalink.clone()).filter(|u| !u.is_empty());
        e.issue = Some(IssueRef {
            id: issue.id.clone(),
            short_id: issue.short_id.clone(),
            project: issue.project.slug.clone(),
            level: issue.level.clone(),
            priority: issue.priority.clone(),
            culprit: issue.culprit.clone(),
            status: issue.status.clone(),
            substatus: issue.substatus.clone(),
            first_seen_utc: d.first,
            last_seen_utc: d.last,
            count: issue.count.unwrap_or(0),
            user_count: issue.user_count.unwrap_or(0),
        });
        e
    }

    async fn poll_inner(&self, ctx: &SyncContext) -> Result<PollOutcome, ProviderError> {
        let project_ids = match self.shared.resolve_project_ids().await? {
            ResolvedProjects::All => Vec::new(),
            ResolvedProjects::Ids(ids) => ids,
            ResolvedProjects::NoneResolved => {
                tracing::warn!("none of the configured projects exist; skipping the issues poll");
                return Ok(PollOutcome::default());
            }
        };
        let start = window_start(ctx);
        let min_level = self.shared.min_level;
        let mut levels = format!("level:[{}]", min_level.levels_at_or_above().join(","));
        for tag in &self.shared.exclude_tags {
            levels.push_str(&format!(" !{tag}"));
        }
        let client = &self.shared.client;

        let regressed_query = self.query(
            format!("is:unresolved is:regressed {levels}"),
            &project_ids,
            IssueWindow::StatsPeriod(REGRESSED_PERIOD.into()),
            IssueSort::Date,
        );
        let regressed_page = client.issues(&regressed_query, |_| false).await?;
        let regressed: Vec<Dated> = regressed_page
            .issues
            .into_iter()
            .filter(|i| i.substatus.as_deref() == Some("regressed") && min_level.admits(&i.level))
            .filter_map(dated)
            .collect();

        let prev: RegressedSnapshot = ctx
            .snapshots
            .get(SNAPSHOT_REGRESSED)
            .await?
            .unwrap_or_default();
        let was_regressed = |id: &str| prev.issues.iter().find(|p| p.id == id);
        let mut current: Vec<RegressedEntry> = Vec::new();
        for d in &regressed {
            if !current.iter().any(|c| c.id == d.issue.id) {
                current.push(RegressedEntry {
                    id: d.issue.id.clone(),
                    since_utc: was_regressed(&d.issue.id).map_or(ctx.server_now, |p| p.since_utc),
                });
            }
        }
        if regressed_page.capped {
            let kept: Vec<_> = prev
                .issues
                .iter()
                .filter(|p| !current.iter().any(|c| c.id == p.id))
                .cloned()
                .collect();
            current.extend(kept);
        }

        if ctx.watermark.is_none() {
            ctx.snapshots
                .put(SNAPSHOT_REGRESSED, &RegressedSnapshot { issues: current })
                .await?;
            return Ok(PollOutcome::default());
        }

        let new_query = self.query(
            format!("is:unresolved {levels}"),
            &project_ids,
            IssueWindow::Range {
                start,
                end: ctx.server_now,
            },
            IssueSort::New,
        );
        let new_page = client
            .issues(&new_query, |page| {
                page.iter().any(|i| i.first_seen.is_some_and(|f| f < start))
            })
            .await?;

        let mut events = Vec::new();
        for d in new_page
            .issues
            .into_iter()
            .filter(|i| min_level.admits(&i.level))
            .filter_map(dated)
            .filter(|d| d.first >= start)
        {
            let times = Times {
                occurred: d.first,
                inferred: false,
            };
            let id = ids::issue_new(&ctx.connection.id, &d.issue.id);
            events.push(
                self.event(ctx, event_types::ISSUE_NEW, &d, times)
                    .with_id(id),
            );
        }
        let mut emitted: Vec<&str> = Vec::new();
        for d in &regressed {
            let id = d.issue.id.as_str();
            if was_regressed(id).is_some() || d.last < start || emitted.contains(&id) {
                continue;
            }
            emitted.push(id);
            let times = Times {
                occurred: ctx.server_now,
                inferred: true,
            };
            let event_id = ids::issue_regressed(&ctx.connection.id, id, ctx.server_now);
            events.push(
                self.event(ctx, event_types::ISSUE_REGRESSED, d, times)
                    .with_id(event_id),
            );
        }

        ctx.snapshots
            .put(SNAPSHOT_REGRESSED, &RegressedSnapshot { issues: current })
            .await?;
        Ok(PollOutcome { events })
    }
}

impl Source for IssuesSource {
    fn name(&self) -> &'static str {
        "issues"
    }

    fn tier(&self) -> Tier {
        Tier::Fast
    }

    fn poll<'a>(
        &'a mut self,
        ctx: &'a SyncContext,
    ) -> BoxFuture<'a, Result<PollOutcome, ProviderError>> {
        Box::pin(self.poll_inner(ctx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::SentryClient;
    use crate::connection::{MinLevel, SentryProviderFactory};
    use chrono::TimeZone;
    use herald_core::config::Config;
    use herald_core::provider::{Identity, ProviderFactory};
    use herald_core::secrets::{MemorySecretStore, SecretStore};
    use herald_core::testing::sync_context;
    use pretty_assertions::assert_eq;
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const ISSUES: &str = "/api/0/organizations/contoso/issues/";
    const PROJECTS: &str = "/api/0/organizations/contoso/projects/";
    const NEW_Q: &str = "is:unresolved level:[error,fatal]";
    const REGRESSED_Q: &str = "is:unresolved is:regressed level:[error,fatal]";

    fn at(h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 3, h, m, 0).unwrap()
    }

    fn secrets() -> Arc<dyn SecretStore> {
        let s = MemorySecretStore::new();
        s.set("c1", "token").unwrap();
        Arc::new(s)
    }

    fn source(
        server: &MockServer,
        slugs: &[&str],
        environments: &[&str],
        exclude_tags: &[&str],
        min_level: MinLevel,
    ) -> IssuesSource {
        let client =
            Arc::new(SentryClient::new(&server.uri(), "contoso", "c1", secrets()).unwrap());
        IssuesSource::new(SentryShared::new(
            client,
            "contoso".into(),
            slugs.iter().map(|s| s.to_string()).collect(),
            environments.iter().map(|s| s.to_string()).collect(),
            exclude_tags.iter().map(|s| s.to_string()).collect(),
            min_level,
        ))
    }

    fn ctx(watermark: Option<DateTime<Utc>>) -> SyncContext {
        let cfg = Config::from_toml_str(
            "[[connections]]\nid = \"c1\"\nprovider = \"sentry\"\norganization = \"contoso\"\n",
        )
        .unwrap();
        let me = Identity {
            id: "7".into(),
            display_name: "Ada".into(),
            unique_name: "ada@example.com".into(),
            group_ids: vec![],
        };
        sync_context(cfg.connections[0].clone(), me, at(10, 0), watermark, false).0
    }

    /// Same snapshots, a later poll.
    fn later(ctx: &SyncContext, now: DateTime<Utc>, watermark: DateTime<Utc>) -> SyncContext {
        SyncContext {
            server_now: now,
            watermark: Some(watermark),
            ..ctx.clone()
        }
    }

    fn issue(id: &str, level: &str, first: DateTime<Utc>, last: DateTime<Utc>, sub: &str) -> Value {
        json!({
            "id": id,
            "shortId": format!("PROJECT-ONE-{id}"),
            "title": format!("Error {id}"),
            "culprit": "app.main",
            "permalink": format!("https://sentry.example.com/organizations/contoso/issues/{id}/"),
            "level": level,
            "priority": "medium",
            "status": "unresolved",
            "substatus": sub,
            "firstSeen": first.to_rfc3339(),
            "lastSeen": last.to_rfc3339(),
            "count": "42",
            "userCount": 3,
            "project": {"id": "11", "slug": "project-one", "name": "Project One"}
        })
    }

    async fn mount_query(server: &MockServer, query: &str, body: Vec<Value>) {
        Mock::given(method("GET"))
            .and(path(ISSUES))
            .and(query_param("query", query))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }

    /// Replaces whatever was mounted before.
    async fn mount_both(server: &MockServer, new: Vec<Value>, regressed: Vec<Value>) {
        server.reset().await;
        mount_query(server, NEW_Q, new).await;
        mount_query(server, REGRESSED_Q, regressed).await;
    }

    async fn requests(server: &MockServer) -> Vec<wiremock::Request> {
        server.received_requests().await.unwrap_or_default()
    }

    fn param(r: &wiremock::Request, key: &str) -> Vec<String> {
        r.url
            .query_pairs()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
            .collect()
    }

    fn types(o: &PollOutcome) -> Vec<(&str, &str)> {
        o.events
            .iter()
            .map(|e| (e.event_type.as_str(), e.issue.as_ref().unwrap().id.as_str()))
            .collect()
    }

    async fn snapshot(c: &SyncContext) -> Option<RegressedSnapshot> {
        c.snapshots.get(SNAPSHOT_REGRESSED).await.unwrap()
    }

    #[tokio::test]
    async fn seed_emits_nothing_but_stores_the_regressed_set() {
        let server = MockServer::start().await;
        mount_both(
            &server,
            vec![issue("1", "error", at(9, 55), at(9, 58), "new")],
            vec![issue("2", "error", at(1, 0), at(9, 58), "regressed")],
        )
        .await;
        let mut src = source(&server, &[], &[], &[], MinLevel::Error);
        let c = ctx(None);
        assert!(src.poll(&c).await.unwrap().events.is_empty());
        assert_eq!(
            snapshot(&c).await.unwrap().issues,
            [RegressedEntry {
                id: "2".into(),
                since_utc: at(10, 0)
            }]
        );
    }

    #[tokio::test]
    async fn new_issues_emit_only_when_first_seen_in_the_window() {
        let server = MockServer::start().await;
        mount_both(
            &server,
            vec![
                issue("1", "error", at(9, 55), at(9, 58), "new"),
                issue("2", "error", at(9, 20), at(9, 58), "ongoing"),
                issue("3", "warning", at(9, 56), at(9, 58), "new"),
            ],
            vec![],
        )
        .await;
        let mut src = source(&server, &[], &[], &[], MinLevel::Error);
        let c = ctx(Some(at(9, 50)));
        let out = src.poll(&c).await.unwrap();
        assert_eq!(types(&out), [("issue.new", "1")]);
        let e = &out.events[0];
        assert_eq!(e.id, "c1:issue:1:new");
        assert_eq!(e.occurred_utc, at(9, 55));
        assert_eq!(e.detected_utc, at(10, 0));
        assert!(!e.inferred);
        assert_eq!(e.actor.kind, ActorKind::System);
        assert_eq!(e.actor.display_name, "Sentry");
        assert_eq!(e.title, "Error 1");
        assert_eq!(e.subtitle.as_deref(), Some("app.main"));
        assert_eq!(e.subject_key, "c1:issue:1");
        assert_eq!(
            e.url.as_deref(),
            Some("https://sentry.example.com/organizations/contoso/issues/1/")
        );
        let i = e.issue.as_ref().unwrap();
        assert_eq!((i.count, i.user_count), (42, 3));
        assert_eq!(i.project, "project-one");
        assert_eq!(i.priority.as_deref(), Some("medium"));
        assert_eq!(i.first_seen_utc, at(9, 55));

        let reqs = requests(&server).await;
        let new_req = reqs.iter().find(|r| param(r, "query") == [NEW_Q]).unwrap();
        assert_eq!(param(new_req, "sort"), ["new"]);
        assert_eq!(param(new_req, "start"), ["2026-12-03T09:40:00"]);
        assert_eq!(param(new_req, "end"), ["2026-12-03T10:00:00"]);
        let reg_req = reqs
            .iter()
            .find(|r| param(r, "query") == [REGRESSED_Q])
            .unwrap();
        assert_eq!(param(reg_req, "statsPeriod"), ["14d"]);
        assert_eq!(param(reg_req, "sort"), ["date"]);
        assert!(param(reg_req, "start").is_empty());
    }

    #[tokio::test]
    async fn regressed_emits_once_across_polls() {
        let server = MockServer::start().await;
        mount_both(&server, vec![], vec![]).await;
        let mut src = source(&server, &[], &[], &[], MinLevel::Error);
        let c = ctx(Some(at(9, 50)));
        assert!(src.poll(&c).await.unwrap().events.is_empty());

        let regressed = vec![issue("2", "fatal", at(1, 0), at(9, 58), "regressed")];
        mount_both(&server, vec![], regressed).await;
        let out = src.poll(&later(&c, at(10, 1), at(10, 0))).await.unwrap();
        assert_eq!(types(&out), [("issue.regressed", "2")]);
        let e = &out.events[0];
        assert!(e.inferred);
        assert_eq!(e.occurred_utc, at(10, 1));
        assert_eq!(e.id, "c1:issue:2:regressed:2026-12-03T10:01:00.000Z");

        let out = src.poll(&later(&c, at(10, 2), at(10, 1))).await.unwrap();
        assert!(out.events.is_empty());
    }

    #[tokio::test]
    async fn regress_resolve_regress_emits_twice() {
        let server = MockServer::start().await;
        let regressed = || vec![issue("2", "error", at(1, 0), at(10, 5), "regressed")];
        let mut src = source(&server, &[], &[], &[], MinLevel::Error);
        let c = ctx(Some(at(9, 50)));
        let mut total = 0;
        for (i, body) in [regressed(), vec![], regressed()].into_iter().enumerate() {
            mount_both(&server, vec![], body).await;
            let m = 10 + i as u32;
            let out = src
                .poll(&later(&c, at(10, m), at(10, m - 1)))
                .await
                .unwrap();
            total += out.events.len();
        }
        assert_eq!(total, 2);
    }

    #[tokio::test]
    async fn stale_regressions_enter_the_snapshot_without_an_event() {
        let server = MockServer::start().await;
        mount_both(
            &server,
            vec![],
            vec![issue("2", "error", at(1, 0), at(8, 0), "regressed")],
        )
        .await;
        let mut src = source(&server, &[], &[], &[], MinLevel::Error);
        let c = ctx(Some(at(9, 50)));
        assert!(src.poll(&c).await.unwrap().events.is_empty());
        assert_eq!(snapshot(&c).await.unwrap().issues.len(), 1);
    }

    #[tokio::test]
    async fn capped_regressed_query_merges_with_the_previous_snapshot() {
        let server = MockServer::start().await;
        let mut src = source(&server, &[], &[], &[], MinLevel::Error);
        let c = ctx(Some(at(9, 50)));
        let prev = RegressedSnapshot {
            issues: vec![RegressedEntry {
                id: "old".into(),
                since_utc: at(8, 0),
            }],
        };
        c.snapshots.put(SNAPSHOT_REGRESSED, &prev).await.unwrap();
        mount_query(&server, NEW_Q, vec![]).await;
        // Every page links to a next one, so the regressed listing hits the page cap.
        Mock::given(method("GET"))
            .and(path(ISSUES))
            .and(query_param("query", REGRESSED_Q))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header(
                        "Link",
                        "<https://example.com/>; rel=\"next\"; results=\"true\"; cursor=\"0:100:0\"",
                    )
                    .set_body_json(vec![issue("2", "error", at(1, 0), at(9, 58), "regressed")]),
            )
            .mount(&server)
            .await;
        let out = src.poll(&c).await.unwrap();
        assert_eq!(types(&out), [("issue.regressed", "2")]);
        let ids: Vec<String> = snapshot(&c)
            .await
            .unwrap()
            .issues
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, ["2", "old"]);
    }

    #[tokio::test]
    async fn since_utc_is_kept_for_ids_already_in_the_snapshot() {
        let server = MockServer::start().await;
        let regressed = || vec![issue("2", "error", at(1, 0), at(10, 5), "regressed")];
        mount_both(&server, vec![], regressed()).await;
        let mut src = source(&server, &[], &[], &[], MinLevel::Error);
        let c = ctx(Some(at(9, 50)));
        assert_eq!(src.poll(&c).await.unwrap().events.len(), 1);
        mount_both(&server, vec![], regressed()).await;
        let out = src.poll(&later(&c, at(10, 7), at(10, 0))).await.unwrap();
        assert!(out.events.is_empty());
        assert_eq!(
            snapshot(&c).await.unwrap().issues,
            [RegressedEntry {
                id: "2".into(),
                since_utc: at(10, 0)
            }]
        );
    }

    #[tokio::test]
    async fn regressed_query_results_with_another_substatus_are_ignored() {
        let server = MockServer::start().await;
        mount_both(
            &server,
            vec![],
            vec![issue("2", "error", at(1, 0), at(9, 58), "ongoing")],
        )
        .await;
        let mut src = source(&server, &[], &[], &[], MinLevel::Error);
        let c = ctx(Some(at(9, 50)));
        assert!(src.poll(&c).await.unwrap().events.is_empty());
        assert!(snapshot(&c).await.unwrap().issues.is_empty());
    }

    #[tokio::test]
    async fn missing_or_non_numeric_counts_fall_back_to_zero() {
        let server = MockServer::start().await;
        let mut bad_count = issue("1", "error", at(9, 55), at(9, 58), "new");
        bad_count["count"] = json!("many");
        bad_count["userCount"] = json!("few");
        let mut missing = issue("3", "error", at(9, 56), at(9, 58), "new");
        missing.as_object_mut().unwrap().remove("count");
        missing.as_object_mut().unwrap().remove("userCount");
        mount_both(&server, vec![bad_count, missing], vec![]).await;
        let mut src = source(&server, &[], &[], &[], MinLevel::Error);
        let out = src.poll(&ctx(Some(at(9, 50)))).await.unwrap();
        assert_eq!(out.events.len(), 2);
        for e in &out.events {
            let i = e.issue.as_ref().unwrap();
            assert_eq!((i.count, i.user_count), (0, 0));
        }
    }

    #[tokio::test]
    async fn failure_leaves_the_snapshot_untouched() {
        let server = MockServer::start().await;
        mount_query(
            &server,
            REGRESSED_Q,
            vec![issue("2", "error", at(1, 0), at(9, 58), "regressed")],
        )
        .await;
        Mock::given(method("GET"))
            .and(path(ISSUES))
            .and(query_param("query", NEW_Q))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let mut src = source(&server, &[], &[], &[], MinLevel::Error);
        let c = ctx(Some(at(9, 50)));
        assert!(src.poll(&c).await.is_err());
        assert_eq!(snapshot(&c).await, None);
    }

    #[tokio::test]
    async fn project_filter_is_minus_one_when_unconfigured_and_ids_when_resolved() {
        let server = MockServer::start().await;
        mount_both(&server, vec![], vec![]).await;
        let mut src = source(&server, &[], &[], &[], MinLevel::Error);
        src.poll(&ctx(Some(at(9, 50)))).await.unwrap();
        for r in requests(&server).await {
            assert_eq!(param(&r, "project"), ["-1"]);
        }

        let server = MockServer::start().await;
        mount_both(&server, vec![], vec![]).await;
        Mock::given(method("GET"))
            .and(path(PROJECTS))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id": "11", "slug": "project-one", "name": "Project One"},
                {"id": "12", "slug": "project-two", "name": "Project Two"}
            ])))
            .mount(&server)
            .await;
        let slugs = ["project-two", "project-one", "gone"];
        let mut src = source(&server, &slugs, &[], &[], MinLevel::Error);
        src.poll(&ctx(Some(at(9, 50)))).await.unwrap();
        let reqs = requests(&server).await;
        let issue_reqs: Vec<_> = reqs.iter().filter(|r| r.url.path() == ISSUES).collect();
        assert_eq!(issue_reqs.len(), 2);
        for r in issue_reqs {
            assert_eq!(param(r, "project"), ["12", "11"]);
        }
    }

    #[tokio::test]
    async fn no_resolvable_projects_polls_nothing_without_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(PROJECTS))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        let mut src = source(&server, &["gone"], &[], &[], MinLevel::Error);
        let out = src.poll(&ctx(Some(at(9, 50)))).await.unwrap();
        assert!(out.events.is_empty());
        assert!(
            requests(&server)
                .await
                .iter()
                .all(|r| r.url.path() != ISSUES)
        );
    }

    #[tokio::test]
    async fn level_and_environment_filters_reach_both_queries() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(ISSUES))
            .respond_with(ResponseTemplate::new(200).set_body_json(Vec::<Value>::new()))
            .mount(&server)
            .await;
        let mut src = source(&server, &[], &["production", "staging"], &[], MinLevel::Warning);
        src.poll(&ctx(Some(at(9, 50)))).await.unwrap();
        let reqs = requests(&server).await;
        let mut queries: Vec<String> = reqs.iter().flat_map(|r| param(r, "query")).collect();
        queries.sort();
        assert_eq!(
            queries,
            [
                "is:unresolved is:regressed level:[warning,error,fatal]",
                "is:unresolved level:[warning,error,fatal]",
            ]
        );
        for r in &reqs {
            assert_eq!(param(r, "environment"), ["production", "staging"]);
        }
    }

    #[tokio::test]
    async fn excluded_tags_become_negated_query_terms() {
        let server = MockServer::start().await;
        let mut src = source(&server, &[], &[], &["third_party:true"], MinLevel::Error);
        mount_query(&server, &format!("{NEW_Q} !third_party:true"), vec![]).await;
        mount_query(&server, &format!("{REGRESSED_Q} !third_party:true"), vec![]).await;
        src.poll(&ctx(Some(at(9, 50)))).await.unwrap();
        assert_eq!(requests(&server).await.len(), 2);
    }

    #[tokio::test]
    async fn new_listing_follows_links_and_stops_after_a_page_with_an_old_issue() {
        let server = MockServer::start().await;
        mount_query(&server, REGRESSED_Q, vec![]).await;
        let link = |cursor: &str| {
            format!("<https://example.com/>; rel=\"next\"; results=\"true\"; cursor=\"{cursor}\"")
        };
        Mock::given(method("GET"))
            .and(path(ISSUES))
            .and(query_param("query", NEW_Q))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Link", link("0:100:0").as_str())
                    .set_body_json(vec![issue("1", "error", at(9, 55), at(9, 58), "new")]),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(ISSUES))
            .and(query_param("query", NEW_Q))
            .and(query_param("cursor", "0:100:0"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Link", link("0:200:0").as_str())
                    .set_body_json(vec![
                        issue("2", "error", at(9, 45), at(9, 58), "new"),
                        issue("3", "error", at(9, 10), at(9, 58), "ongoing"),
                    ]),
            )
            .with_priority(1)
            .mount(&server)
            .await;
        let mut src = source(&server, &[], &[], &[], MinLevel::Error);
        let out = src.poll(&ctx(Some(at(9, 50)))).await.unwrap();
        assert_eq!(types(&out), [("issue.new", "1"), ("issue.new", "2")]);
        let new_calls = requests(&server)
            .await
            .iter()
            .filter(|r| param(r, "query") == [NEW_Q])
            .count();
        assert_eq!(new_calls, 2);
    }

    #[tokio::test]
    async fn catch_up_is_propagated_to_events() {
        let server = MockServer::start().await;
        mount_both(
            &server,
            vec![issue("1", "error", at(9, 55), at(9, 58), "new")],
            vec![],
        )
        .await;
        let mut src = source(&server, &[], &[], &[], MinLevel::Error);
        let mut c = ctx(Some(at(9, 50)));
        c.catch_up = true;
        let out = src.poll(&c).await.unwrap();
        assert!(out.events[0].catch_up);
    }

    #[tokio::test]
    async fn issues_without_timestamps_are_skipped() {
        let server = MockServer::start().await;
        let mut broken = issue("1", "error", at(9, 55), at(9, 58), "new");
        broken.as_object_mut().unwrap().remove("lastSeen");
        mount_both(
            &server,
            vec![broken, issue("2", "error", at(9, 55), at(9, 58), "new")],
            vec![],
        )
        .await;
        let mut src = source(&server, &[], &[], &[], MinLevel::Error);
        let out = src.poll(&ctx(Some(at(9, 50)))).await.unwrap();
        assert_eq!(types(&out), [("issue.new", "2")]);
    }

    #[test]
    fn declared_source_names_match_the_connection() {
        let cfg = Config::from_toml_str(
            "[[connections]]\nid = \"c1\"\nprovider = \"sentry\"\nauth = { method = \"token\" }\norganization = \"contoso\"\n",
        )
        .unwrap();
        let conn = SentryProviderFactory
            .connect(&cfg.connections[0], secrets())
            .unwrap();
        let declared: Vec<_> = SentryProviderFactory
            .sources()
            .iter()
            .map(|s| (s.name, s.tier))
            .collect();
        let actual: Vec<_> = conn
            .sources()
            .iter()
            .map(|s| (s.name(), s.tier()))
            .collect();
        assert_eq!(declared, actual);
    }

    #[test]
    fn window_start_applies_the_overlap_and_lookback_floor() {
        let lookback = Duration::days(ctx(None).config.polling.max_lookback_days);
        assert_eq!(window_start(&ctx(None)), at(10, 0) - lookback);
        assert_eq!(window_start(&ctx(Some(at(9, 50)))), at(9, 40));
        let old = at(10, 0) - lookback - Duration::days(1);
        assert_eq!(window_start(&ctx(Some(old))), at(10, 0) - lookback);
    }
}
