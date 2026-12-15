//! Whether the bus would dispatch a hook for an event, minus enabled, snooze and debounce.

use serde_json::Value;

use crate::config::{HookAction, HookConfig};
use crate::event::Event;
use crate::hooks::matcher::CompiledHookFilter;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GateReason {
    Type,
    Match,
    CatchUp,
    Test,
}

impl GateReason {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::Type => "type not in on",
            Self::Match => "match failed",
            Self::CatchUp => "catch-up events excluded",
            Self::Test => "test events excluded",
        }
    }
}

/// A hook's `on` and `match` compiled once, plus its catch-up, test and open-url rules.
pub struct HookGate {
    filter: CompiledHookFilter,
    catch_up: bool,
    include_test: bool,
    open_url: bool,
}

impl HookGate {
    pub fn new(hook: &HookConfig) -> Self {
        Self {
            filter: CompiledHookFilter::new(&hook.on, &hook.r#match),
            catch_up: hook.catch_up,
            include_test: hook.include_test,
            open_url: hook.action == Some(HookAction::OpenUrl),
        }
    }

    /// Would dispatch run this hook for `event` (`json` is its serialised form)?
    pub fn matches(&self, event: &Event, json: &Value) -> bool {
        self.reason(event, Some(json)).is_none() && !(self.open_url && event.url.is_none())
    }

    /// First gate that rejects `event`, in dispatch order. No url check: explain reports that as an error.
    pub(crate) fn reason(&self, event: &Event, json: Option<&Value>) -> Option<GateReason> {
        if !self.filter.type_matches(&event.event_type) {
            Some(GateReason::Type)
        } else if !json.is_some_and(|j| self.filter.table_matches(j)) {
            Some(GateReason::Match)
        } else if event.catch_up && !self.catch_up {
            Some(GateReason::CatchUp)
        } else if event.test && !self.include_test {
            Some(GateReason::Test)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::MatchValue;
    use crate::event::ConnectionRef;
    use chrono::Utc;

    fn event(event_type: &str) -> Event {
        let now = Utc::now();
        Event::new(
            ConnectionRef {
                id: "c1".into(),
                provider: "fake".into(),
            },
            event_type,
            now,
            now,
            "title",
            "c1:pr:r1:7",
        )
    }

    fn hook(on: &str) -> HookConfig {
        HookConfig {
            name: "h".into(),
            on: vec![on.into()],
            ..HookConfig::default()
        }
    }

    fn fires(h: &HookConfig, e: &Event) -> bool {
        let json = serde_json::to_value(e).unwrap();
        HookGate::new(h).matches(e, &json)
    }

    #[test]
    fn on_glob_hit_and_miss() {
        assert!(fires(&hook("pr.*"), &event("pr.created")));
        assert!(!fires(&hook("run.*"), &event("pr.created")));
    }

    #[test]
    fn match_table_pass_and_fail() {
        let mut h = hook("pr.*");
        h.r#match
            .insert("title".into(), MatchValue::One("title".into()));
        assert!(fires(&h, &event("pr.created")));
        h.r#match
            .insert("title".into(), MatchValue::One("other".into()));
        assert!(!fires(&h, &event("pr.created")));
    }

    #[test]
    fn catch_up_events_need_the_opt_in() {
        let mut e = event("pr.created");
        e.catch_up = true;
        let mut h = hook("pr.*");
        h.catch_up = false;
        assert!(!fires(&h, &e));
        h.catch_up = true;
        assert!(fires(&h, &e));
    }

    #[test]
    fn test_events_need_the_opt_in() {
        let mut e = event("pr.created");
        e.test = true;
        let mut h = hook("pr.*");
        h.include_test = false;
        assert!(!fires(&h, &e));
        h.include_test = true;
        assert!(fires(&h, &e));
    }

    #[test]
    fn open_url_without_a_url_is_skipped() {
        let mut h = hook("pr.*");
        h.action = Some(HookAction::OpenUrl);
        let mut e = event("pr.created");
        assert!(!fires(&h, &e));
        e.url = Some("https://example.com/a".into());
        assert!(fires(&h, &e));
    }
}
