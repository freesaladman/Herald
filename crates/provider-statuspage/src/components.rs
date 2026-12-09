//! Fast-tier source: component status changes, found by diffing against the last poll.

use std::collections::BTreeMap;
use std::sync::Arc;

use futures_util::future::BoxFuture;
use herald_core::event::{Event, event_types, ids, subject};
use herald_core::provider::{PollOutcome, ProviderError, Source, SyncContext, Tier};
use serde_json::json;

use crate::client::Component;
use crate::connection::{Impact, StatusPageShared};
use crate::incidents::system_actor;

const SNAPSHOT: &str = "components";

pub struct ComponentsSource {
    shared: Arc<StatusPageShared>,
}

/// Component id to status at the last poll.
type Statuses = BTreeMap<String, String>;

fn label(status: &str) -> String {
    status.replace('_', " ")
}

impl ComponentsSource {
    pub fn new(shared: Arc<StatusPageShared>) -> Self {
        Self { shared }
    }

    fn event(&self, ctx: &SyncContext, page: &str, c: &Component, from: &str) -> Event {
        let (occurred, inferred) = match c.updated_at {
            Some(t) => (t, false),
            None => (ctx.server_now, true),
        };
        let mut e = Event::new(
            ctx.connection.clone(),
            event_types::STATUS_COMPONENT_CHANGED,
            occurred,
            ctx.server_now,
            format!("{}: {}", c.name, label(&c.status)),
            subject::status_component(&ctx.connection.id, &c.id),
        )
        .with_id(ids::status_component(
            &ctx.connection.id,
            &c.id,
            &c.status,
            occurred,
        ));
        e.inferred = inferred;
        e.catch_up = ctx.catch_up;
        e.actor = system_actor(page);
        e.subtitle = Some(format!("was {}", label(from)));
        e.url = Some(self.shared.client.base_url().to_string());
        e.data = json!({
            "id": c.id,
            "name": c.name,
            "from": from,
            "to": c.status,
            "impact": Impact::of_component_status(&c.status).as_str(),
            "page": page,
        });
        e
    }

    async fn poll_inner(&self, ctx: &SyncContext) -> Result<PollOutcome, ProviderError> {
        let resp = self.shared.client.components().await?;
        let current: Statuses = resp
            .components
            .iter()
            .filter(|c| !c.group)
            .map(|c| (c.id.clone(), c.status.clone()))
            .collect();
        let prev: Option<Statuses> = ctx.snapshots.get(SNAPSHOT).await?;
        let mut events = Vec::new();
        if let (Some(_), Some(prev)) = (ctx.watermark, prev.as_ref()) {
            for c in resp.components.iter().filter(|c| !c.group) {
                let Some(from) = prev.get(&c.id).filter(|f| **f != c.status) else {
                    continue;
                };
                let impact =
                    Impact::of_component_status(from).max(Impact::of_component_status(&c.status));
                if !self.shared.components.matches(&c.name) || impact < self.shared.min_impact {
                    continue;
                }
                events.push(self.event(ctx, &resp.page.name, c, from));
            }
        }
        ctx.snapshots.put(SNAPSHOT, &current).await?;
        Ok(PollOutcome { events })
    }
}

impl Source for ComponentsSource {
    fn name(&self) -> &'static str {
        "components"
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
    use crate::incidents::tests::{at, ctx, shared};
    use herald_core::event::ActorKind;
    use pretty_assertions::assert_eq;
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn comp(id: &str, name: &str, status: &str, updated: chrono::DateTime<chrono::Utc>) -> Value {
        json!({"id": id, "name": name, "status": status, "group": false, "updated_at": updated.to_rfc3339(), "position": 1})
    }

    async fn mount(server: &MockServer, components: Vec<Value>) {
        server.reset().await;
        Mock::given(method("GET"))
            .and(path("/api/v2/components.json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"page": {"id": "p1", "name": "Example Status"}, "components": components}),
            ))
            .mount(server)
            .await;
    }

    fn later(ctx: &SyncContext) -> SyncContext {
        SyncContext {
            watermark: Some(at(11, 0)),
            ..ctx.clone()
        }
    }

    #[tokio::test]
    async fn seeds_then_reports_changes() {
        let server = MockServer::start().await;
        let mut src = ComponentsSource::new(shared(&server, &[], Impact::None));
        let seed = ctx(None);
        mount(
            &server,
            vec![
                comp("c1", "API", "operational", at(8, 0)),
                comp("c2", "Web", "operational", at(8, 0)),
                json!({"id": "g1", "name": "Group", "status": "operational", "group": true}),
            ],
        )
        .await;
        assert!(src.poll(&seed).await.unwrap().events.is_empty());

        mount(
            &server,
            vec![
                comp("c1", "API", "major_outage", at(11, 30)),
                comp("c2", "Web", "operational", at(8, 0)),
                comp("c3", "New", "partial_outage", at(11, 31)),
            ],
        )
        .await;
        let events = src.poll(&later(&seed)).await.unwrap().events;
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.event_type, "status.component.changed");
        assert_eq!(e.title, "API: major outage");
        assert_eq!(e.subtitle.as_deref(), Some("was operational"));
        assert_eq!(e.occurred_utc, at(11, 30));
        assert!(!e.inferred);
        assert_eq!(e.actor.kind, ActorKind::System);
        assert_eq!(e.subject_key, "s1:status:component:c1");
        assert!(e.id.starts_with("s1:status:component:c1:major_outage:"));
        assert_eq!(
            e.data,
            json!({
                "id": "c1", "name": "API", "from": "operational", "to": "major_outage",
                "impact": "critical", "page": "Example Status",
            })
        );

        // Unchanged on the next poll: nothing new. Recovery is reported with impact none.
        assert!(src.poll(&later(&seed)).await.unwrap().events.is_empty());
        mount(
            &server,
            vec![
                comp("c1", "API", "operational", at(11, 50)),
                comp("c2", "Web", "operational", at(8, 0)),
                comp("c3", "New", "partial_outage", at(11, 31)),
            ],
        )
        .await;
        let events = src.poll(&later(&seed)).await.unwrap().events;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data["impact"], "none");
        assert_eq!(events[0].data["from"], "major_outage");
    }

    #[tokio::test]
    async fn name_and_impact_filters_apply() {
        let server = MockServer::start().await;
        let mut src = ComponentsSource::new(shared(&server, &["API*"], Impact::Major));
        let seed = ctx(None);
        let base = |api: &str, web: &str, edge: &str| {
            vec![
                comp("c1", "API", api, at(11, 30)),
                comp("c2", "Web", web, at(11, 30)),
                comp("c3", "API Edge", edge, at(11, 30)),
            ]
        };
        mount(&server, base("operational", "operational", "operational")).await;
        src.poll(&seed).await.unwrap();
        mount(
            &server,
            base("degraded_performance", "major_outage", "partial_outage"),
        )
        .await;
        let events = src.poll(&later(&seed)).await.unwrap().events;
        let names: Vec<&str> = events
            .iter()
            .map(|e| e.data["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["API Edge"]);
    }

    #[tokio::test]
    async fn throttled_maps_to_provider_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(429))
            .mount(&server)
            .await;
        let mut src = ComponentsSource::new(shared(&server, &[], Impact::None));
        let err = src.poll(&ctx(None)).await.unwrap_err();
        assert!(matches!(err, ProviderError::Throttled { .. }));
    }
}
