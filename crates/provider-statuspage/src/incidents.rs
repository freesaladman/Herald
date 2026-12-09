//! Fast-tier source: incidents opened, updated and resolved.

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use futures_util::future::BoxFuture;
use herald_core::event::{Actor, ActorKind, Event, event_types, ids, subject};
use herald_core::provider::{PollOutcome, ProviderError, Source, SyncContext, Tier};
use serde_json::json;

use crate::client::{Incident, IncidentUpdate};
use crate::connection::{Impact, StatusPageShared};

/// Event ids are deterministic, so reaching back past the watermark only costs duplicates the bus drops.
const WINDOW_OVERLAP: Duration = Duration::minutes(10);
const SUBTITLE_CHARS: usize = 200;

pub struct IncidentsSource {
    shared: Arc<StatusPageShared>,
}

/// Start of the poll window: watermark minus the overlap, never older than the lookback.
fn window_start(ctx: &SyncContext, watermark: DateTime<Utc>) -> DateTime<Utc> {
    let floor = ctx.server_now - Duration::days(ctx.config.polling.max_lookback_days);
    (watermark - WINDOW_OVERLAP).max(floor)
}

/// One line, at most `SUBTITLE_CHARS` characters.
pub(crate) fn short(text: &str) -> Option<String> {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    if flat.chars().count() <= SUBTITLE_CHARS {
        return Some(flat);
    }
    let cut: String = flat.chars().take(SUBTITLE_CHARS - 3).collect();
    Some(format!("{cut}..."))
}

pub(crate) fn system_actor(name: &str) -> Actor {
    Actor {
        kind: ActorKind::System,
        id: String::new(),
        display_name: name.to_string(),
        unique_name: None,
    }
}

impl IncidentsSource {
    pub fn new(shared: Arc<StatusPageShared>) -> Self {
        Self { shared }
    }

    fn admits(&self, incident: &Incident) -> bool {
        if Impact::of_incident(&incident.impact) < self.shared.min_impact {
            return false;
        }
        let filter = &self.shared.components;
        filter.is_empty()
            || incident.components.is_empty()
            || incident.components.iter().any(|c| filter.matches(&c.name))
    }

    #[allow(clippy::too_many_arguments)]
    fn event(
        &self,
        ctx: &SyncContext,
        event_type: &str,
        incident: &Incident,
        page: &str,
        step: &str,
        update: Option<&IncidentUpdate>,
        occurred: DateTime<Utc>,
        title: String,
    ) -> Event {
        let update_id = match update {
            Some(u) if step != "opened" => u.id.as_str(),
            _ => incident.id.as_str(),
        };
        let mut e = Event::new(
            ctx.connection.clone(),
            event_type,
            occurred,
            ctx.server_now,
            title,
            subject::status_incident(&ctx.connection.id, &incident.id),
        )
        .with_id(ids::status_incident(
            &ctx.connection.id,
            &incident.id,
            step,
            update_id,
        ));
        e.catch_up = ctx.catch_up;
        e.actor = system_actor(page);
        e.subtitle = update.and_then(|u| short(&u.body));
        e.url = incident
            .shortlink
            .clone()
            .filter(|u| !u.is_empty())
            .or_else(|| Some(self.shared.client.base_url().to_string()));
        let status = update.map_or(incident.status.as_str(), |u| u.status.as_str());
        e.data = json!({
            "id": incident.id,
            "name": incident.name,
            "status": status,
            "impact": incident.impact,
            "components": incident.components.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            "page": page,
        });
        e
    }

    fn incident_events(
        &self,
        ctx: &SyncContext,
        incident: &Incident,
        page: &str,
        start: DateTime<Utc>,
        out: &mut Vec<Event>,
    ) {
        let mut updates: Vec<(DateTime<Utc>, &IncidentUpdate)> = incident
            .incident_updates
            .iter()
            .filter_map(|u| u.created_at.map(|t| (t, u)))
            .collect();
        updates.sort_by_key(|(t, _)| *t);
        let name = &incident.name;
        if let Some(created) = incident.created_at.filter(|c| *c >= start) {
            out.push(self.event(
                ctx,
                event_types::STATUS_INCIDENT_OPENED,
                incident,
                page,
                "opened",
                updates.first().map(|(_, u)| *u),
                created,
                format!("Incident: {name}"),
            ));
        }
        for (i, (at, u)) in updates.iter().enumerate() {
            if *at < start {
                continue;
            }
            let (event_type, step, title) = match u.status.as_str() {
                "resolved" | "postmortem" => (
                    event_types::STATUS_INCIDENT_RESOLVED,
                    "resolved",
                    format!("Resolved: {name}"),
                ),
                _ if i > 0 => (
                    event_types::STATUS_INCIDENT_UPDATED,
                    "updated",
                    format!("Update: {name}"),
                ),
                _ => continue,
            };
            out.push(self.event(ctx, event_type, incident, page, step, Some(u), *at, title));
        }
    }

    async fn poll_inner(&self, ctx: &SyncContext) -> Result<PollOutcome, ProviderError> {
        let Some(watermark) = ctx.watermark else {
            return Ok(PollOutcome::default());
        };
        let start = window_start(ctx, watermark);
        let client = &self.shared.client;
        let unresolved = client.unresolved_incidents().await?;
        let recent = client.recent_incidents().await?;
        let page = if recent.page.name.is_empty() {
            unresolved.page.name.clone()
        } else {
            recent.page.name.clone()
        };
        let mut seen: Vec<String> = Vec::new();
        let mut events = Vec::new();
        for incident in unresolved.incidents.iter().chain(recent.incidents.iter()) {
            if seen.contains(&incident.id) {
                continue;
            }
            seen.push(incident.id.clone());
            if self.admits(incident) {
                self.incident_events(ctx, incident, &page, start, &mut events);
            }
        }
        Ok(PollOutcome { events })
    }
}

impl Source for IncidentsSource {
    fn name(&self) -> &'static str {
        "incidents"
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
pub(crate) mod tests {
    use super::*;
    use crate::client::StatusPageClient;
    use crate::connection::ComponentFilter;
    use chrono::TimeZone;
    use herald_core::config::Config;
    use herald_core::provider::Identity;
    use herald_core::testing::sync_context;
    use pretty_assertions::assert_eq;
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    pub(crate) fn at(h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 3, h, m, 0).unwrap()
    }

    pub(crate) fn ctx(watermark: Option<DateTime<Utc>>) -> SyncContext {
        let cfg = Config::from_toml_str(
            "[[connections]]\nid = \"s1\"\nprovider = \"statuspage\"\nbase_url = \"https://status.example.com\"\n",
        )
        .unwrap();
        let me = Identity {
            id: "status.example.com".into(),
            display_name: "Example".into(),
            unique_name: "status.example.com".into(),
            group_ids: vec![],
        };
        sync_context(cfg.connections[0].clone(), me, at(12, 0), watermark, false).0
    }

    pub(crate) fn shared(
        server: &MockServer,
        components: &[&str],
        min_impact: Impact,
    ) -> Arc<StatusPageShared> {
        let patterns: Vec<String> = components.iter().map(|s| s.to_string()).collect();
        Arc::new(StatusPageShared {
            client: Arc::new(StatusPageClient::new(&server.uri()).unwrap()),
            components: ComponentFilter::new(&patterns).unwrap(),
            min_impact,
        })
    }

    fn update(id: &str, status: &str, body: &str, t: DateTime<Utc>) -> Value {
        json!({"id": id, "status": status, "body": body, "created_at": t.to_rfc3339(), "extra": 1})
    }

    fn incident(
        id: &str,
        impact: &str,
        comps: &[&str],
        created: DateTime<Utc>,
        updates: Vec<Value>,
    ) -> Value {
        let status = updates
            .first()
            .and_then(|u| u["status"].as_str())
            .unwrap_or("investigating")
            .to_string();
        json!({
            "id": id,
            "name": format!("Elevated errors {id}"),
            "status": status,
            "impact": impact,
            "shortlink": format!("https://stspg.example.com/{id}"),
            "created_at": created.to_rfc3339(),
            "incident_updates": updates,
            "components": comps.iter().map(|c| json!({"id": c, "name": c})).collect::<Vec<_>>(),
        })
    }

    async fn mount(server: &MockServer, unresolved: Vec<Value>, recent: Vec<Value>) {
        server.reset().await;
        let page = json!({"id": "p1", "name": "Example Status"});
        Mock::given(method("GET"))
            .and(path("/api/v2/incidents/unresolved.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"page": page, "incidents": unresolved})),
            )
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v2/incidents.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"page": page, "incidents": recent})),
            )
            .mount(server)
            .await;
    }

    async fn poll(
        server: &MockServer,
        components: &[&str],
        min_impact: Impact,
        ctx: &SyncContext,
    ) -> Result<Vec<Event>, ProviderError> {
        let mut s = IncidentsSource::new(shared(server, components, min_impact));
        s.poll(ctx).await.map(|o| o.events)
    }

    fn types(events: &[Event]) -> Vec<&str> {
        events.iter().map(|e| e.event_type.as_str()).collect()
    }

    #[tokio::test]
    async fn first_sync_seeds_silently() {
        let server = MockServer::start().await;
        mount(
            &server,
            vec![incident(
                "i1",
                "major",
                &["API"],
                at(11, 30),
                vec![update("u1", "investigating", "Looking", at(11, 30))],
            )],
            vec![],
        )
        .await;
        let events = poll(&server, &[], Impact::None, &ctx(None)).await.unwrap();
        assert!(events.is_empty());
    }

    #[tokio::test]
    async fn new_incident_emits_opened_with_pinned_data() {
        let server = MockServer::start().await;
        let inc = incident(
            "i1",
            "major",
            &["API", "Web"],
            at(11, 50),
            vec![update(
                "u1",
                "investigating",
                "We are looking\ninto it.",
                at(11, 50),
            )],
        );
        mount(&server, vec![inc.clone()], vec![inc]).await;
        let events = poll(&server, &[], Impact::None, &ctx(Some(at(11, 45))))
            .await
            .unwrap();
        assert_eq!(types(&events), vec!["status.incident.opened"]);
        let e = &events[0];
        assert_eq!(e.id, "s1:status:incident:i1:opened:i1");
        assert_eq!(e.title, "Incident: Elevated errors i1");
        assert_eq!(e.subtitle.as_deref(), Some("We are looking into it."));
        assert_eq!(e.url.as_deref(), Some("https://stspg.example.com/i1"));
        assert_eq!(e.subject_key, "s1:status:incident:i1");
        assert_eq!(e.occurred_utc, at(11, 50));
        assert_eq!(e.actor.kind, ActorKind::System);
        assert_eq!(
            e.data,
            json!({
                "id": "i1",
                "name": "Elevated errors i1",
                "status": "investigating",
                "impact": "major",
                "components": ["API", "Web"],
                "page": "Example Status",
            })
        );
    }

    #[tokio::test]
    async fn update_and_resolve_emit_their_own_events() {
        let server = MockServer::start().await;
        let inc = incident(
            "i1",
            "minor",
            &["API"],
            at(10, 0),
            vec![
                update("u3", "resolved", "Fixed.", at(11, 55)),
                update("u2", "identified", "Found the cause.", at(11, 40)),
                update("u1", "investigating", "Looking", at(10, 0)),
            ],
        );
        mount(&server, vec![], vec![inc]).await;
        let events = poll(&server, &[], Impact::None, &ctx(Some(at(11, 30))))
            .await
            .unwrap();
        assert_eq!(
            types(&events),
            vec!["status.incident.updated", "status.incident.resolved"]
        );
        assert_eq!(events[0].id, "s1:status:incident:i1:updated:u2");
        assert_eq!(events[0].data["status"], "identified");
        assert_eq!(events[1].id, "s1:status:incident:i1:resolved:u3");
        assert_eq!(events[1].title, "Resolved: Elevated errors i1");
        assert_eq!(events[1].subtitle.as_deref(), Some("Fixed."));
    }

    #[tokio::test]
    async fn old_incidents_and_unresolved_duplicates_are_not_repeated() {
        let server = MockServer::start().await;
        let old = incident(
            "i0",
            "minor",
            &["API"],
            at(8, 0),
            vec![update("u0", "resolved", "Done", at(9, 0))],
        );
        let fresh = incident(
            "i1",
            "minor",
            &["API"],
            at(11, 50),
            vec![update("u1", "investigating", "x", at(11, 50))],
        );
        mount(&server, vec![fresh.clone()], vec![fresh, old]).await;
        let events = poll(&server, &[], Impact::None, &ctx(Some(at(11, 45))))
            .await
            .unwrap();
        assert_eq!(types(&events), vec!["status.incident.opened"]);
    }

    #[tokio::test]
    async fn component_and_impact_filters_apply() {
        let server = MockServer::start().await;
        let api = incident(
            "i1",
            "major",
            &["API Gateway"],
            at(11, 50),
            vec![update("u1", "investigating", "x", at(11, 50))],
        );
        let db = incident(
            "i2",
            "major",
            &["Database"],
            at(11, 50),
            vec![update("u2", "investigating", "x", at(11, 50))],
        );
        let minor = incident(
            "i3",
            "minor",
            &["API Gateway"],
            at(11, 50),
            vec![update("u3", "investigating", "x", at(11, 50))],
        );
        let bare = incident(
            "i4",
            "major",
            &[],
            at(11, 50),
            vec![update("u4", "investigating", "x", at(11, 50))],
        );
        mount(&server, vec![], vec![api, db, minor, bare]).await;
        let events = poll(&server, &["api*"], Impact::Major, &ctx(Some(at(11, 45))))
            .await
            .unwrap();
        let ids: Vec<&str> = events
            .iter()
            .map(|e| e.data["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["i1", "i4"]);
    }

    #[tokio::test]
    async fn throttled_maps_to_provider_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "30"))
            .mount(&server)
            .await;
        let err = poll(&server, &[], Impact::None, &ctx(Some(at(11, 45))))
            .await
            .unwrap_err();
        assert_eq!(
            err,
            ProviderError::Throttled {
                retry_after: std::time::Duration::from_secs(30)
            }
        );
    }

    #[test]
    fn short_flattens_and_truncates() {
        assert_eq!(short("  \n "), None);
        assert_eq!(short("a  b\nc").as_deref(), Some("a b c"));
        let long = "x".repeat(500);
        let s = short(&long).unwrap();
        assert_eq!(s.chars().count(), SUBTITLE_CHARS);
        assert!(s.ends_with("..."));
    }
}
