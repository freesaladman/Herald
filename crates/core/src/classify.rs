//! Sets actor kind, severity, level and alert on events before they are stored or broadcast.

use std::collections::BTreeMap;

use globset::GlobMatcher;
use serde_json::Value;

use crate::config::{Config, EventSetting, NotifyConfig, build_glob, resolve_level};
use crate::event::{ActorKind, Category, Event, Level, Severity, event_types as t};
use crate::hooks::CompiledHookFilter;
use crate::provider::Identity;

pub struct Classifier {
    me: BTreeMap<String, String>,
    bots: BTreeMap<String, Vec<GlobMatcher>>,
    notify: NotifyConfig,
    connection_notify: BTreeMap<String, NotifyConfig>,
    /// Per connection id, then event type. Values that fail to parse are left out.
    events: BTreeMap<String, BTreeMap<String, EventSetting>>,
    rules: Vec<(CompiledHookFilter, Level)>,
}

fn compile(patterns: &[String]) -> Vec<GlobMatcher> {
    patterns
        .iter()
        .filter_map(|p| match build_glob(p) {
            Ok(g) => Some(g.compile_matcher()),
            Err(e) => {
                tracing::warn!(pattern = %p, error = %e, "skipping invalid glob");
                None
            }
        })
        .collect()
}

fn any_match(globs: &[GlobMatcher], s: &str) -> bool {
    globs.iter().any(|g| g.is_match(s))
}

fn data_str<'a>(e: &'a Event, key: &str) -> Option<&'a str> {
    e.data.get(key).and_then(Value::as_str)
}

impl Classifier {
    pub fn new(config: &Config, identities: &BTreeMap<String, Identity>) -> Self {
        Self {
            me: identities
                .iter()
                .map(|(c, i)| (c.clone(), i.id.clone()))
                .collect(),
            bots: config
                .connections
                .iter()
                .map(|c| (c.id.clone(), compile(&c.bots)))
                .collect(),
            notify: config.notify.clone(),
            connection_notify: config
                .connections
                .iter()
                .map(|c| (c.id.clone(), c.notify.clone()))
                .collect(),
            events: config
                .connections
                .iter()
                .map(|c| {
                    let settings = c
                        .events
                        .keys()
                        .filter_map(|ty| Some((ty.clone(), c.event_setting(ty)?)))
                        .collect();
                    (c.id.clone(), settings)
                })
                .collect(),
            rules: config
                .notify
                .rules
                .iter()
                .filter_map(|r| {
                    let level = Level::parse(&r.level)?;
                    Some((CompiledHookFilter::new(&r.on, &r.r#match), level))
                })
                .collect(),
        }
    }

    /// True when the event's connection turns its type off, so it is dropped before classify and storage. Test events and core types are never off.
    pub fn is_off(&self, e: &Event) -> bool {
        !e.test
            && !t::CORE.contains(&e.event_type.as_str())
            && self.event_setting(e) == Some(EventSetting::Off)
    }

    fn event_setting(&self, e: &Event) -> Option<EventSetting> {
        self.events
            .get(&e.connection.id)?
            .get(&e.event_type)
            .copied()
    }

    pub fn classify(&self, e: &mut Event) {
        e.actor.kind = self.actor_kind(e);
        if e.event_type != t::CATCHUP_SUMMARY {
            e.severity = severity(e);
        }
        e.level = self.level(e);
        e.alert = e.level == Level::Alert;
    }

    fn actor_kind(&self, e: &Event) -> ActorKind {
        if t::is_system_type(&e.event_type) {
            return ActorKind::System;
        }
        if !e.actor.id.is_empty()
            && self
                .me
                .get(&e.connection.id)
                .is_some_and(|id| id.eq_ignore_ascii_case(&e.actor.id))
        {
            return ActorKind::Me;
        }
        if let Some(globs) = self.bots.get(&e.connection.id) {
            let unique = e.actor.unique_name.as_deref().unwrap_or("");
            let names = [unique, e.actor.display_name.as_str()];
            if names.iter().any(|n| !n.is_empty() && any_match(globs, n)) {
                return ActorKind::Bot;
            }
        }
        e.actor.kind
    }

    fn level(&self, e: &Event) -> Level {
        let level = match e.event_type.as_str() {
            t::AUTH_FAILED | t::SOURCE_DISABLED | t::CATCHUP_SUMMARY => Level::Alert,
            t::RECORD_ACTIVATED | t::TIMER_FIRED => Level::Pane,
            ty => match self.event_setting(e) {
                Some(EventSetting::Level(l)) => l,
                // Off never reaches here through the bus (`is_off` drops it first), so it falls through like unset.
                _ => self.rule_level(e).unwrap_or_else(|| {
                    Category::of(ty).map_or(Level::Alert, |category| {
                        resolve_level(
                            &self.notify,
                            self.connection_notify.get(&e.connection.id),
                            category,
                            e.via_group,
                        )
                    })
                }),
            },
        };
        match e.actor.kind {
            ActorKind::Me | ActorKind::Bot => level.at_most(Level::Pane),
            _ => level,
        }
    }

    /// Level of the first rule matching the event, if any.
    fn rule_level(&self, e: &Event) -> Option<Level> {
        if self.rules.is_empty() {
            return None;
        }
        let json = match serde_json::to_value(e) {
            Ok(v) => v,
            Err(_) => {
                tracing::warn!(event_type = %e.event_type, "cannot match notify rules");
                return None;
            }
        };
        self.rules
            .iter()
            .find(|(filter, _)| filter.matches(&e.event_type, &json))
            .map(|(_, level)| *level)
    }
}

fn severity(e: &Event) -> Severity {
    use Severity::{Critical, Info, Success, Warn};
    let flag = |k: &str| e.data.get(k).and_then(Value::as_bool).unwrap_or(false);
    match e.event_type.as_str() {
        t::RUN_STAGE_FAILED | t::DEPLOY_FAILED | t::PR_CONFLICTS_DETECTED | t::AUTH_FAILED => {
            Critical
        }
        t::RUN_COMPLETED => match e.run.as_ref().map(|r| r.result.as_str()) {
            Some("failed") => Critical,
            Some("canceled" | "partiallySucceeded") => Warn,
            Some("succeeded") => Success,
            _ => Info,
        },
        t::PR_VOTE_CHANGED => match e.data.get("vote").and_then(Value::as_i64) {
            Some(-10) => Critical,
            Some(-5) => Warn,
            Some(5 | 10) => Success,
            _ => Info,
        },
        t::PR_POLICY_CHANGED => match data_str(e, "state") {
            Some("rejected" | "failed" | "broken" | "error") => Critical,
            Some("approved" | "succeeded") => Success,
            _ => Info,
        },
        t::PR_REREVIEW_NEEDED
        | t::APPROVAL_PENDING
        | t::PR_MENTIONED
        | t::DEPLOY_CANCELED
        | t::SOURCE_DISABLED => Warn,
        t::STATUS_COMPONENT_CHANGED if data_str(e, "to") == Some("operational") => Success,
        t::STATUS_INCIDENT_OPENED | t::STATUS_INCIDENT_UPDATED | t::STATUS_COMPONENT_CHANGED => {
            match data_str(e, "impact") {
                Some("critical" | "major") => Critical,
                Some("minor") => Warn,
                _ => Info,
            }
        }
        t::STATUS_INCIDENT_RESOLVED => Success,
        t::WATCH_MATCHED => Warn,
        t::ISSUE_NEW | t::ISSUE_REGRESSED => match e.issue.as_ref().map(|i| i.level.as_str()) {
            Some("fatal") => Critical,
            Some("error") => Warn,
            _ => Info,
        },
        t::PR_REVIEWER_ADDED if flag("isMe") || flag("isMyGroup") => Warn,
        t::PR_COMPLETED | t::DEPLOY_SUCCEEDED | t::PR_CONFLICTS_CLEARED => Success,
        t::APPROVAL_COMPLETED if e.approval.as_ref().is_some_and(|a| a.status == "approved") => {
            Success
        }
        _ => Info,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{
        ApprovalRef, ConnectionRef, DeploymentRef, IssueRef, PrRef, PrRole, RunRef,
    };
    use chrono::{DateTime, Utc};
    use serde_json::json;

    fn identity() -> Identity {
        Identity {
            id: "me-id".into(),
            display_name: "Me".into(),
            unique_name: "me@example.com".into(),
            group_ids: vec![],
        }
    }

    fn classifier(extra: &str) -> Classifier {
        let toml = format!(
            "{extra}\n[[connections]]\nid = \"conn-a\"\nprovider = \"fake\"\nbots = [\"Build\\\\*\", \"svc-*@example.com\"]\n"
        );
        let cfg = Config::from_toml_str(&toml).expect("config");
        let ids = BTreeMap::from([("conn-a".to_string(), identity())]);
        Classifier::new(&cfg, &ids)
    }

    fn classifier_with_conn(extra: &str, conn_extra: &str) -> Classifier {
        let toml = format!(
            "{extra}
[[connections]]
id = \"conn-a\"
provider = \"fake\"
{conn_extra}
[[connections]]
id = \"conn-b\"
provider = \"fake\"
"
        );
        let cfg = Config::from_toml_str(&toml).expect("config");
        let ids = BTreeMap::from([("conn-a".to_string(), identity())]);
        Classifier::new(&cfg, &ids)
    }

    fn event(ty: &str, actor_id: &str, name: &str) -> Event {
        let now: DateTime<Utc> = DateTime::UNIX_EPOCH;
        let mut e = Event::new(
            ConnectionRef {
                id: "conn-a".into(),
                provider: "fake".into(),
            },
            ty,
            now,
            now,
            "t",
            "conn-a:connection",
        );
        e.actor.id = actor_id.into();
        e.actor.display_name = name.into();
        e
    }

    fn run_ref(result: &str) -> RunRef {
        RunRef {
            id: "1".into(),
            definition: "d".into(),
            source_branch: "b".into(),
            reason: "manual".into(),
            status: "completed".into(),
            result: result.into(),
            stage: None,
        }
    }

    #[test]
    fn actor_rules() {
        let c = classifier("");
        let mut e = event(t::PR_COMMENT_ADDED, "me-id", "Someone");
        c.classify(&mut e);
        assert_eq!(e.actor.kind, ActorKind::Me);

        let mut e = event(t::PR_COMMENT_ADDED, "x", "Build\\Service");
        c.classify(&mut e);
        assert_eq!(e.actor.kind, ActorKind::Bot);

        let mut e = event(t::PR_COMMENT_ADDED, "x", "Pat");
        e.actor.unique_name = Some("SVC-scan@example.com".into());
        c.classify(&mut e);
        assert_eq!(e.actor.kind, ActorKind::Bot);

        let mut e = event(t::PR_COMMENT_ADDED, "x", "Pat");
        c.classify(&mut e);
        assert_eq!(e.actor.kind, ActorKind::Human);

        let mut e = event(t::PR_COMMENT_ADDED, "x", "Pat");
        e.actor.kind = ActorKind::Bot;
        c.classify(&mut e);
        assert_eq!(e.actor.kind, ActorKind::Bot);

        let mut e = event(t::RUN_COMPLETED, "me-id", "Me");
        c.classify(&mut e);
        assert_eq!(e.actor.kind, ActorKind::System);

        let mut e = event(t::PR_COMMENT_ADDED, "x", "Pat");
        e.actor.kind = ActorKind::System;
        c.classify(&mut e);
        assert_eq!(e.actor.kind, ActorKind::System);

        let mut e = event(t::PR_COMMENT_ADDED, "me-id", "Me");
        e.connection.id = "conn-b".into();
        c.classify(&mut e);
        assert_eq!(e.actor.kind, ActorKind::Human);
    }

    fn deployment(status: &str) -> DeploymentRef {
        DeploymentRef {
            release_id: "1".into(),
            release_name: "r".into(),
            definition: "d".into(),
            environment: Some("prod".into()),
            deployment_id: Some("2".into()),
            status: Some(status.into()),
        }
    }

    fn approval(status: &str) -> ApprovalRef {
        ApprovalRef {
            id: "1".into(),
            kind: "k".into(),
            stage: "s".into(),
            status: status.into(),
        }
    }

    fn issue_ref(level: &str) -> IssueRef {
        IssueRef {
            level: level.into(),
            ..IssueRef::default()
        }
    }

    type Setup = fn(&mut Event);

    #[test]
    fn severity_table() {
        let rows: Vec<(&str, &str, Setup, Severity)> = vec![
            (
                "run failed",
                t::RUN_COMPLETED,
                |e| e.run = Some(run_ref("failed")),
                Severity::Critical,
            ),
            (
                "run canceled",
                t::RUN_COMPLETED,
                |e| e.run = Some(run_ref("canceled")),
                Severity::Warn,
            ),
            (
                "run partiallySucceeded",
                t::RUN_COMPLETED,
                |e| e.run = Some(run_ref("partiallySucceeded")),
                Severity::Warn,
            ),
            (
                "run succeeded",
                t::RUN_COMPLETED,
                |e| e.run = Some(run_ref("succeeded")),
                Severity::Success,
            ),
            (
                "run unknown result",
                t::RUN_COMPLETED,
                |e| e.run = Some(run_ref("weird")),
                Severity::Info,
            ),
            (
                "run stage failed",
                t::RUN_STAGE_FAILED,
                |_| {},
                Severity::Critical,
            ),
            (
                "deploy failed",
                t::DEPLOY_FAILED,
                |e| e.deployment = Some(deployment("failed")),
                Severity::Critical,
            ),
            (
                "deploy canceled",
                t::DEPLOY_CANCELED,
                |e| e.deployment = Some(deployment("canceled")),
                Severity::Warn,
            ),
            (
                "deploy succeeded",
                t::DEPLOY_SUCCEEDED,
                |e| e.deployment = Some(deployment("succeeded")),
                Severity::Success,
            ),
            (
                "vote -10",
                t::PR_VOTE_CHANGED,
                |e| e.data = json!({"vote": -10}),
                Severity::Critical,
            ),
            (
                "vote -5",
                t::PR_VOTE_CHANGED,
                |e| e.data = json!({"vote": -5}),
                Severity::Warn,
            ),
            (
                "vote 5",
                t::PR_VOTE_CHANGED,
                |e| e.data = json!({"vote": 5}),
                Severity::Success,
            ),
            (
                "vote 10",
                t::PR_VOTE_CHANGED,
                |e| e.data = json!({"vote": 10}),
                Severity::Success,
            ),
            (
                "vote 0",
                t::PR_VOTE_CHANGED,
                |e| e.data = json!({"vote": 0}),
                Severity::Info,
            ),
            (
                "conflicts detected",
                t::PR_CONFLICTS_DETECTED,
                |_| {},
                Severity::Critical,
            ),
            (
                "conflicts cleared",
                t::PR_CONFLICTS_CLEARED,
                |_| {},
                Severity::Success,
            ),
            (
                "policy rejected",
                t::PR_POLICY_CHANGED,
                |e| e.data = json!({"state": "rejected"}),
                Severity::Critical,
            ),
            (
                "policy failed",
                t::PR_POLICY_CHANGED,
                |e| e.data = json!({"state": "failed"}),
                Severity::Critical,
            ),
            (
                "policy broken",
                t::PR_POLICY_CHANGED,
                |e| e.data = json!({"state": "broken"}),
                Severity::Critical,
            ),
            (
                "policy error",
                t::PR_POLICY_CHANGED,
                |e| e.data = json!({"state": "error"}),
                Severity::Critical,
            ),
            (
                "policy approved",
                t::PR_POLICY_CHANGED,
                |e| e.data = json!({"state": "approved"}),
                Severity::Success,
            ),
            (
                "policy succeeded",
                t::PR_POLICY_CHANGED,
                |e| e.data = json!({"state": "succeeded"}),
                Severity::Success,
            ),
            (
                "policy pending",
                t::PR_POLICY_CHANGED,
                |e| e.data = json!({"state": "pending"}),
                Severity::Info,
            ),
            (
                "policy running",
                t::PR_POLICY_CHANGED,
                |e| e.data = json!({"state": "running"}),
                Severity::Info,
            ),
            ("auth failed", t::AUTH_FAILED, |_| {}, Severity::Critical),
            (
                "rereview needed",
                t::PR_REREVIEW_NEEDED,
                |_| {},
                Severity::Warn,
            ),
            (
                "issue new fatal",
                t::ISSUE_NEW,
                |e| e.issue = Some(issue_ref("fatal")),
                Severity::Critical,
            ),
            (
                "issue regressed error",
                t::ISSUE_REGRESSED,
                |e| e.issue = Some(issue_ref("error")),
                Severity::Warn,
            ),
            (
                "issue new warning",
                t::ISSUE_NEW,
                |e| e.issue = Some(issue_ref("warning")),
                Severity::Info,
            ),
            ("issue new no ref", t::ISSUE_NEW, |_| {}, Severity::Info),
            (
                "approval pending",
                t::APPROVAL_PENDING,
                |e| e.approval = Some(approval("pending")),
                Severity::Warn,
            ),
            (
                "approval approved",
                t::APPROVAL_COMPLETED,
                |e| e.approval = Some(approval("approved")),
                Severity::Success,
            ),
            (
                "approval rejected",
                t::APPROVAL_COMPLETED,
                |e| e.approval = Some(approval("rejected")),
                Severity::Info,
            ),
            (
                "reviewer isMe",
                t::PR_REVIEWER_ADDED,
                |e| e.data = json!({"isMe": true, "isMyGroup": false}),
                Severity::Warn,
            ),
            (
                "reviewer isMyGroup",
                t::PR_REVIEWER_ADDED,
                |e| e.data = json!({"isMe": false, "isMyGroup": true}),
                Severity::Warn,
            ),
            (
                "reviewer neither",
                t::PR_REVIEWER_ADDED,
                |e| e.data = json!({"isMe": false, "isMyGroup": false}),
                Severity::Info,
            ),
            ("pr mentioned", t::PR_MENTIONED, |_| {}, Severity::Warn),
            (
                "source disabled",
                t::SOURCE_DISABLED,
                |_| {},
                Severity::Warn,
            ),
            ("pr completed", t::PR_COMPLETED, |_| {}, Severity::Success),
            ("comment added", t::PR_COMMENT_ADDED, |_| {}, Severity::Info),
            (
                "catchup keeps preset",
                t::CATCHUP_SUMMARY,
                |e| e.severity = Severity::Critical,
                Severity::Critical,
            ),
        ];
        let c = classifier("");
        for (name, ty, setup, expected) in rows {
            let mut e = event(ty, "x", "P");
            setup(&mut e);
            c.classify(&mut e);
            assert_eq!(e.severity, expected, "row: {name}");
        }
    }

    fn level_of(c: &Classifier, mut e: Event) -> (Level, bool) {
        c.classify(&mut e);
        (e.level, e.alert)
    }

    fn group_event(ty: &str) -> Event {
        let mut e = event(ty, "x", "Pat");
        e.via_group = true;
        e
    }

    #[test]
    fn default_levels() {
        let c = classifier("");
        assert_eq!(
            level_of(&c, event(t::PR_COMMENT_ADDED, "x", "Pat")),
            (Level::Alert, true)
        );
        assert_eq!(
            level_of(&c, event(t::PR_COMMENT_ADDED, "me-id", "Me")),
            (Level::Pane, false)
        );
        assert_eq!(
            level_of(&c, event(t::PR_COMMENT_ADDED, "x", "Build\\Svc")),
            (Level::Pane, false)
        );
        assert_eq!(
            level_of(&c, event(t::RUN_COMPLETED, "x", "Pat")),
            (Level::Alert, true)
        );
        assert_eq!(
            level_of(&c, group_event(t::PR_CREATED)),
            (Level::Alert, true)
        );

        let mut e = event(t::PR_COMMENT_ADDED, "x", "Pat");
        e.catch_up = true;
        e.test = true;
        assert_eq!(level_of(&c, e), (Level::Alert, true));
    }

    #[test]
    fn category_levels_and_actor_cap() {
        let c = classifier("[notify]\npr = \"pane\"\nrun = \"ignore\"\n");
        assert_eq!(
            level_of(&c, event(t::PR_COMMENT_ADDED, "x", "Pat")),
            (Level::Pane, false)
        );
        assert_eq!(
            level_of(&c, event(t::RUN_COMPLETED, "x", "Pat")),
            (Level::Ignore, false)
        );
        assert_eq!(
            level_of(&c, event(t::DEPLOY_FAILED, "x", "Pat")),
            (Level::Alert, true)
        );
        assert_eq!(
            level_of(&c, event(t::RUN_COMPLETED, "x", "Build\\Svc")),
            (Level::Ignore, false)
        );
        assert_eq!(
            level_of(&c, event(t::PR_COMMENT_ADDED, "me-id", "Me")),
            (Level::Pane, false)
        );
    }

    #[test]
    fn group_levels_apply_only_via_group() {
        let c = classifier("[notify]\npr = \"alert\"\n[notify.group]\npr = \"pane\"\n");
        assert_eq!(
            level_of(&c, group_event(t::PR_CREATED)),
            (Level::Pane, false)
        );
        assert_eq!(
            level_of(&c, event(t::PR_CREATED, "x", "Pat")),
            (Level::Alert, true)
        );
    }

    #[test]
    fn connection_overrides_global() {
        let c = classifier_with_conn(
            "[notify.group]\npr = \"pane\"\n",
            "notify = { pr = \"ignore\" }\n",
        );
        assert_eq!(
            level_of(&c, group_event(t::PR_CREATED)),
            (Level::Ignore, false)
        );
        assert_eq!(
            level_of(&c, event(t::PR_CREATED, "x", "Pat")),
            (Level::Ignore, false)
        );
        let mut other = event(t::PR_CREATED, "x", "Pat");
        other.connection.id = "conn-b".into();
        assert_eq!(level_of(&c, other), (Level::Alert, true));
    }

    #[test]
    fn system_types_ignore_notify() {
        let all = [
            "pr", "branch", "run", "release", "deploy", "approval", "issue", "status", "watch",
        ]
        .map(|k| format!("{k} = \"ignore\""))
        .join("\n");
        let c = classifier(&format!("[notify]\n{all}\n"));
        for ty in [t::AUTH_FAILED, t::SOURCE_DISABLED, t::CATCHUP_SUMMARY] {
            assert_eq!(
                level_of(&c, event(ty, "x", "Pat")),
                (Level::Alert, true),
                "{ty}"
            );
        }
        assert_eq!(
            level_of(&c, event(t::RECORD_ACTIVATED, "x", "Pat")),
            (Level::Pane, false)
        );
    }

    #[test]
    fn timer_fired_is_pane_even_when_a_rule_says_alert() {
        for on in ["timer.*", "*"] {
            let c = classifier(&format!(
                "[[notify.rules]]
on = [\"{on}\"]
level = \"alert\"
"
            ));
            let mut e = event(t::TIMER_FIRED, "", "Herald");
            c.classify(&mut e);
            assert_eq!((e.level, e.alert), (Level::Pane, false), "{on}");
            assert_eq!(e.actor.kind, ActorKind::System);
            assert!(!e.in_pane());
        }
    }

    const ALL_IGNORE: &str = "[notify]
pr = \"ignore\"
branch = \"ignore\"
run = \"ignore\"
release = \"ignore\"
deploy = \"ignore\"
approval = \"ignore\"
issue = \"ignore\"
";

    const ACCEPTANCE_RULES: &str = r#"
[[notify.rules]]
on = ["pr.reviewer.added"]
match = { "data.isMe" = "true", viaGroup = "false" }
level = "alert"

[[notify.rules]]
on = ["pr.comment.replied"]
match = { "actor.kind" = ["human", "bot"] }
level = "alert"

[[notify.rules]]
on = ["run.completed"]
match = { "run.result" = "failed", "pr.id" = "*" }
level = "alert"

[[notify.rules]]
on = ["pr.policy.changed"]
match = { "data.state" = ["rejected", "failed", "broken", "error"], "data.previousState" = ["approved", "succeeded", "queued", "running", "notSet"] }
level = "alert"
"#;

    fn acceptance_classifier() -> Classifier {
        classifier(&format!("{ALL_IGNORE}{ACCEPTANCE_RULES}"))
    }

    fn with_pr(mut e: Event) -> Event {
        e.pr = Some(PrRef {
            id: 7,
            title: "x".into(),
            source_branch: "refs/heads/f".into(),
            target_branch: "refs/heads/main".into(),
            is_draft: false,
            role: PrRole::Author,
        });
        e
    }

    fn reviewer_added(actor_id: &str, is_me: bool, via_group: bool) -> Event {
        let mut e = event(t::PR_REVIEWER_ADDED, actor_id, "Pat");
        e.data = json!({"isMe": is_me});
        e.via_group = via_group;
        e
    }

    fn run_completed(result: &str, with_pr_ref: bool) -> Event {
        let mut e = event(t::RUN_COMPLETED, "x", "Pat");
        e.run = Some(run_ref(result));
        if with_pr_ref { with_pr(e) } else { e }
    }

    fn policy_changed(state: &str, previous: &str) -> Event {
        let mut e = event(t::PR_POLICY_CHANGED, "x", "Pat");
        e.data = json!({"state": state, "previousState": previous});
        e
    }

    #[test]
    fn acceptance_rules_alert_only_their_targets() {
        let c = acceptance_classifier();
        let alert = (Level::Alert, true);
        let ignore = (Level::Ignore, false);

        assert_eq!(level_of(&c, reviewer_added("x", true, false)), alert);
        assert_eq!(
            level_of(&c, event(t::PR_COMMENT_REPLIED, "x", "Pat")),
            alert
        );
        assert_eq!(level_of(&c, run_completed("failed", true)), alert);
        assert_eq!(level_of(&c, policy_changed("rejected", "approved")), alert);

        assert_eq!(level_of(&c, reviewer_added("x", true, true)), ignore);
        assert_eq!(level_of(&c, reviewer_added("x", false, false)), ignore);
        assert_eq!(
            level_of(&c, event(t::PR_COMMENT_REPLIED, "me-id", "Me")),
            ignore
        );
        assert_eq!(level_of(&c, run_completed("failed", false)), ignore);
        assert_eq!(level_of(&c, run_completed("succeeded", true)), ignore);
        assert_eq!(level_of(&c, policy_changed("rejected", "rejected")), ignore);
        assert_eq!(level_of(&c, policy_changed("approved", "approved")), ignore);
        for ty in [
            t::PR_CREATED,
            t::BRANCH_PUSHED,
            t::RELEASE_CREATED,
            t::DEPLOY_FAILED,
            t::APPROVAL_PENDING,
        ] {
            assert_eq!(level_of(&c, event(ty, "x", "Pat")), ignore, "{ty}");
        }
    }

    #[test]
    fn rules_still_get_capped_for_bots_and_me() {
        let c = acceptance_classifier();
        assert_eq!(
            level_of(&c, event(t::PR_COMMENT_REPLIED, "x", r"Build\Svc")),
            (Level::Pane, false)
        );
        assert_eq!(
            level_of(&c, reviewer_added("me-id", true, false)),
            (Level::Pane, false)
        );
    }

    #[test]
    fn first_matching_rule_wins() {
        let c = classifier(
            r#"
[[notify.rules]]
on = ["pr.*"]
match = { "data.isMe" = "true" }
level = "pane"

[[notify.rules]]
on = ["pr.reviewer.added"]
level = "alert"

[[notify.rules]]
on = ["*"]
level = "ignore"
"#,
        );
        assert_eq!(
            level_of(&c, reviewer_added("x", true, false)),
            (Level::Pane, false)
        );
        assert_eq!(
            level_of(&c, reviewer_added("x", false, false)),
            (Level::Alert, true)
        );
        assert_eq!(
            level_of(&c, event(t::PR_CREATED, "x", "Pat")),
            (Level::Ignore, false)
        );
    }

    #[test]
    fn unmatched_events_fall_back_to_the_lookup() {
        let c = classifier_with_conn(
            "[notify]
run = \"ignore\"
[notify.group]
pr = \"pane\"
[[notify.rules]]
on = [\"deploy.failed\"]
level = \"pane\"
",
            "notify = { branch = \"ignore\" }
",
        );
        assert_eq!(
            level_of(&c, event(t::DEPLOY_FAILED, "x", "Pat")),
            (Level::Pane, false)
        );
        assert_eq!(
            level_of(&c, event(t::RUN_COMPLETED, "x", "Pat")),
            (Level::Ignore, false)
        );
        assert_eq!(
            level_of(&c, group_event(t::PR_CREATED)),
            (Level::Pane, false)
        );
        assert_eq!(
            level_of(&c, event(t::BRANCH_PUSHED, "x", "Pat")),
            (Level::Ignore, false)
        );
        assert_eq!(
            level_of(&c, event(t::PR_CREATED, "x", "Pat")),
            (Level::Alert, true)
        );
    }

    #[test]
    fn rules_never_apply_to_system_arms() {
        let c = classifier(
            "[[notify.rules]]
on = [\"*\"]
level = \"ignore\"
",
        );
        for ty in [t::AUTH_FAILED, t::SOURCE_DISABLED, t::CATCHUP_SUMMARY] {
            assert_eq!(
                level_of(&c, event(ty, "x", "Pat")),
                (Level::Alert, true),
                "{ty}"
            );
        }
        assert_eq!(
            level_of(&c, event(t::RECORD_ACTIVATED, "x", "Pat")),
            (Level::Pane, false)
        );
        assert_eq!(
            level_of(&c, event(t::PR_CREATED, "x", "Pat")),
            (Level::Ignore, false)
        );
    }

    #[test]
    fn rule_can_match_connection_id() {
        let c = classifier_with_conn(
            "[[notify.rules]]
on = [\"pr.*\"]
match = { \"connection.id\" = \"conn-b\" }
level = \"ignore\"
",
            "",
        );
        let mut other = event(t::PR_CREATED, "x", "Pat");
        other.connection.id = "conn-b".into();
        assert_eq!(level_of(&c, other), (Level::Ignore, false));
        assert_eq!(
            level_of(&c, event(t::PR_CREATED, "x", "Pat")),
            (Level::Alert, true)
        );
    }

    #[test]
    fn per_type_level_beats_rules_and_falls_through_when_unset() {
        let c = classifier_with_conn(
            "[[notify.rules]]
on = [\"pr.*\"]
level = \"alert\"
",
            "events = { \"pr.created\" = \"ignore\", \"pr.completed\" = \"off\" }",
        );
        assert_eq!(
            level_of(&c, event(t::PR_CREATED, "x", "Pat")),
            (Level::Ignore, false)
        );
        // Unset type falls through to the matching rule.
        assert_eq!(
            level_of(&c, event(t::PR_COMMENT_ADDED, "x", "Pat")),
            (Level::Alert, true)
        );
        // Off is not a level: it falls through too.
        assert_eq!(
            level_of(&c, event(t::PR_COMPLETED, "x", "Pat")),
            (Level::Alert, true)
        );
        // Another connection has no per-type setting.
        let mut other = event(t::PR_CREATED, "x", "Pat");
        other.connection.id = "conn-b".into();
        assert_eq!(level_of(&c, other), (Level::Alert, true));
    }

    #[test]
    fn per_type_level_falls_through_to_category_and_is_still_capped() {
        let c = classifier_with_conn(
            "[notify]
pr = \"pane\"
",
            "events = { \"pr.created\" = \"alert\" }",
        );
        assert_eq!(
            level_of(&c, event(t::PR_CREATED, "x", "Pat")),
            (Level::Alert, true)
        );
        assert_eq!(
            level_of(&c, event(t::PR_COMMENT_ADDED, "x", "Pat")),
            (Level::Pane, false)
        );
        assert_eq!(
            level_of(&c, event(t::PR_CREATED, "me-id", "Me")),
            (Level::Pane, false)
        );
    }

    #[test]
    fn is_off_applies_to_the_configured_connection_and_type_only() {
        let c = classifier_with_conn(
            "",
            "events = { \"pr.created\" = \"off\", \"pr.completed\" = \"pane\" }",
        );
        assert!(c.is_off(&event(t::PR_CREATED, "x", "Pat")));
        assert!(!c.is_off(&event(t::PR_COMPLETED, "x", "Pat")));
        assert!(!c.is_off(&event(t::PR_COMMENT_ADDED, "x", "Pat")));

        let mut other = event(t::PR_CREATED, "x", "Pat");
        other.connection.id = "conn-b".into();
        assert!(!c.is_off(&other));

        let mut test = event(t::PR_CREATED, "x", "Pat");
        test.test = true;
        assert!(!c.is_off(&test));

        // Validation rejects core types here, so build the config by hand.
        let mut cfg =
            Config::from_toml_str("[[connections]]\nid = \"conn-a\"\nprovider = \"fake\"\n")
                .unwrap();
        cfg.connections[0]
            .events
            .insert(t::TIMER_FIRED.into(), "off".into());
        let c = Classifier::new(&cfg, &BTreeMap::new());
        assert!(!c.is_off(&event(t::TIMER_FIRED, "x", "Pat")));
    }
}
