//! Fast-tier source: compares the watched value with the last poll.

use std::sync::Arc;

use futures_util::future::BoxFuture;
use herald_core::event::{Actor, ActorKind, Event, event_types, ids, subject};
use herald_core::provider::{PollOutcome, ProviderError, Source, SyncContext, Tier};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::WatchClient;
use crate::settings::{Rule, Settings};

const SNAPSHOT_STATE: &str = "watch:state";

/// What the last successful poll saw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchState {
    pub value: Value,
    /// Whether the threshold or regex condition held.
    #[serde(default)]
    pub matched: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Changed,
    Matched,
    Cleared,
}

impl Step {
    fn kind(self) -> &'static str {
        match self {
            Step::Changed => "changed",
            Step::Matched => "matched",
            Step::Cleared => "cleared",
        }
    }
}

/// Strings without quotes, everything else as JSON.
pub fn display(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn number(v: &Value, path: &str) -> Result<f64, ProviderError> {
    let n = match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    };
    n.filter(|n| n.is_finite()).ok_or_else(|| {
        ProviderError::Other(format!("value at {path} is not a number: {}", display(v)))
    })
}

/// The new state and the event step it implies. `prev` of `None` is the seeding poll.
pub fn evaluate(
    rule: &Rule,
    path: &str,
    prev: Option<&WatchState>,
    cur: &Value,
) -> Result<(WatchState, Option<Step>), ProviderError> {
    let matched = match rule {
        Rule::Change => false,
        Rule::Threshold { op, operand, .. } => op.holds(number(cur, path)?, *operand),
        Rule::Regex(re) => re.is_match(&display(cur)),
    };
    let state = WatchState {
        value: cur.clone(),
        matched,
    };
    let step = prev.and_then(|p| match rule {
        Rule::Change => (p.value != *cur).then_some(Step::Changed),
        _ if matched && !p.matched => Some(Step::Matched),
        _ if !matched && p.matched => Some(Step::Cleared),
        _ => None,
    });
    Ok((state, step))
}

pub struct WatchSource {
    settings: Arc<Settings>,
    client: Arc<WatchClient>,
}

impl WatchSource {
    pub fn new(settings: Arc<Settings>, client: Arc<WatchClient>) -> Self {
        Self { settings, client }
    }

    fn event(&self, ctx: &SyncContext, step: Step, from: &Value, to: &Value) -> Event {
        let s = &self.settings;
        let title = match step {
            Step::Matched => format!("{} matched: {}", s.label, display(to)),
            _ => format!("{}: {}", s.label, display(to)),
        };
        let mut e = Event::new(
            ctx.connection.clone(),
            match step {
                Step::Matched => event_types::WATCH_MATCHED,
                _ => event_types::WATCH_CHANGED,
            },
            ctx.server_now,
            ctx.server_now,
            title,
            subject::watch(&ctx.connection.id),
        )
        .with_id(ids::watch(&ctx.connection.id, step.kind(), ctx.server_now));
        e.inferred = true;
        e.catch_up = ctx.catch_up;
        e.actor = Actor {
            kind: ActorKind::System,
            id: String::new(),
            display_name: "JSON watch".into(),
            unique_name: None,
        };
        e.subtitle = Some(format!("was {}", display(from)));
        e.url = Some(s.url.clone());
        let mut data = json!({
            "label": s.label,
            "url": s.url,
            "path": s.path,
            "from": from,
            "to": to,
        });
        if let Some(obj) = data.as_object_mut() {
            match (&s.rule, step) {
                (Rule::Threshold { op, raw, .. }, Step::Matched) => {
                    obj.insert("op".into(), op.as_str().into());
                    obj.insert("value".into(), raw.clone().into());
                }
                (Rule::Regex(re), Step::Matched) => {
                    obj.insert("op".into(), "matches".into());
                    obj.insert("value".into(), re.as_str().into());
                }
                _ => {}
            }
            if step == Step::Cleared {
                obj.insert("cleared".into(), true.into());
            }
        }
        e.data = data;
        e
    }

    async fn poll_inner(&mut self, ctx: &SyncContext) -> Result<PollOutcome, ProviderError> {
        let doc = self.client.fetch().await?;
        let cur = doc.pointer(&self.settings.path).ok_or_else(|| {
            ProviderError::Transient(format!("path {} not found in response", self.settings.path))
        })?;
        // No watermark means seed: record the value without diffing against stale state.
        let prev: Option<WatchState> = if ctx.watermark.is_none() {
            None
        } else {
            ctx.snapshots.get(SNAPSHOT_STATE).await?
        };
        let (state, step) = evaluate(&self.settings.rule, &self.settings.path, prev.as_ref(), cur)?;
        let events = match (step, prev.as_ref()) {
            (Some(step), Some(p)) => vec![self.event(ctx, step, &p.value, cur)],
            _ => Vec::new(),
        };
        if prev.as_ref() != Some(&state) {
            ctx.snapshots.put(SNAPSHOT_STATE, &state).await?;
        }
        Ok(PollOutcome { events })
    }
}

impl Source for WatchSource {
    fn name(&self) -> &'static str {
        "watch"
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
