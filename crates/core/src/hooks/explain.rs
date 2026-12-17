//! Hook dry-run: what would dispatch do with an event, without running anything.

use serde::{Deserialize, Serialize};

use crate::config::{Config, HookAction, HookConfig};
use crate::event::Event;
use crate::hooks::gate::{GateReason, HookGate};
use crate::hooks::runner::{build_spec, check_open_url};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookExplain {
    pub hook: String,
    pub enabled: bool,
    pub matched: bool,
    pub reason: Option<String>,
    pub argv: Option<Vec<String>>,
    pub open_url: Option<String>,
    pub error: Option<String>,
}

/// Every configured hook against `event`, in config order. Ignores snooze and debounce.
pub fn explain(config: &Config, event: &Event) -> Vec<HookExplain> {
    let json = serde_json::to_value(event).ok();
    config
        .hooks
        .iter()
        .map(|hook| {
            let reason = if !hook.enabled {
                Some("disabled")
            } else {
                HookGate::new(hook)
                    .reason(event, json.as_ref())
                    .map(GateReason::text)
            };
            match reason {
                Some(r) => HookExplain {
                    matched: false,
                    reason: Some(r.into()),
                    ..blank(hook)
                },
                None => preview(hook, event),
            }
        })
        .collect()
}

/// What running `hook` on `event` would do, with no gating.
pub fn preview(hook: &HookConfig, event: &Event) -> HookExplain {
    let mut out = HookExplain {
        matched: true,
        ..blank(hook)
    };
    if hook.action == Some(HookAction::OpenUrl) {
        let checked = match event.url.as_deref() {
            Some(raw) => check_open_url(raw),
            None => Err("event has no url".to_string()),
        };
        match checked {
            Ok(url) => out.open_url = Some(url.to_string()),
            Err(e) => out.error = Some(e),
        }
        return out;
    }
    let spec = serde_json::to_value(event)
        .map_err(|e| format!("could not serialise event: {e}"))
        .and_then(|json| build_spec(hook, &json, event));
    match spec {
        Ok(s) => out.argv = Some(s.argv),
        Err(e) => out.error = Some(e),
    }
    out
}

fn blank(hook: &HookConfig) -> HookExplain {
    HookExplain {
        hook: hook.name.clone(),
        enabled: hook.enabled,
        matched: false,
        reason: None,
        argv: None,
        open_url: None,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{MatchValue, RunSpec};
    use crate::event::{ConnectionRef, Event};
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

    fn hook(name: &str, on: &str) -> HookConfig {
        HookConfig {
            name: name.into(),
            on: vec![on.into()],
            run: Some(RunSpec {
                default: Some(vec!["notify".into(), "{title}".into()]),
                ..RunSpec::default()
            }),
            ..HookConfig::default()
        }
    }

    fn config(hooks: Vec<HookConfig>) -> Config {
        Config {
            hooks,
            ..Config::default()
        }
    }

    #[test]
    fn reasons_follow_the_dispatch_gates() {
        let mut off = hook("off", "pr.*");
        off.enabled = false;
        let wrong_type = hook("wrong-type", "run.*");
        let mut no_match = hook("no-match", "pr.*");
        no_match
            .r#match
            .insert("title".into(), MatchValue::One("other".into()));
        let mut no_catch_up = hook("no-catch-up", "pr.*");
        no_catch_up.include_test = true;
        let mut no_test = hook("no-test", "pr.*");
        no_test.catch_up = true;
        no_test.include_test = false;
        let cfg = config(vec![off, wrong_type, no_match, no_catch_up, no_test]);

        let mut e = event("pr.created");
        e.catch_up = true;
        e.test = true;
        let got: Vec<_> = explain(&cfg, &e)
            .into_iter()
            .map(|x| (x.hook, x.enabled, x.matched, x.reason))
            .collect();
        let r = |s: &str| Some(s.to_string());
        assert_eq!(
            got,
            [
                ("off".into(), false, false, r("disabled")),
                ("wrong-type".into(), true, false, r("type not in on")),
                ("no-match".into(), true, false, r("match failed")),
                (
                    "no-catch-up".into(),
                    true,
                    false,
                    r("catch-up events excluded")
                ),
                ("no-test".into(), true, false, r("test events excluded")),
            ]
        );
    }

    #[test]
    fn open_url_hook_without_a_url_still_explains_as_matched() {
        let mut open = hook("open", "pr.*");
        open.action = Some(HookAction::OpenUrl);
        open.run = None;
        let out = explain(&config(vec![open]), &event("pr.created"));
        assert!(out[0].matched && out[0].reason.is_none());
        assert_eq!(out[0].error.as_deref(), Some("event has no url"));
    }

    #[test]
    fn matched_hook_reports_expanded_argv_and_serialises_camel_case() {
        let out = explain(&config(vec![hook("ok", "pr.*")]), &event("pr.created"));
        assert_eq!(out.len(), 1);
        assert!(out[0].matched);
        assert_eq!(out[0].reason, None);
        assert_eq!(out[0].argv, Some(vec!["notify".into(), "title".into()]));
        let json = serde_json::to_value(&out[0]).unwrap();
        assert!(json.get("openUrl").is_some());
    }

    #[test]
    fn shell_safety_and_missing_placeholders_surface_as_errors() {
        let mut shell = hook("shell", "pr.*");
        shell.run = Some(RunSpec {
            default: Some(vec!["sh".into(), "-c".into(), "echo {title}".into()]),
            ..RunSpec::default()
        });
        let mut missing = hook("missing", "pr.*");
        missing.run = Some(RunSpec {
            default: Some(vec!["notify".into(), "{nope.x}".into()]),
            ..RunSpec::default()
        });
        let out = explain(&config(vec![shell, missing]), &event("pr.created"));
        assert!(out[0].matched && out[0].argv.is_none());
        assert!(out[0].error.as_deref().unwrap().contains("shell command"));
        assert_eq!(
            out[1].error.as_deref(),
            Some("missing placeholder {nope.x}")
        );
    }

    #[test]
    fn preview_ignores_gates_and_handles_open_url() {
        let mut open = hook("open", "run.*");
        open.enabled = false;
        open.action = Some(HookAction::OpenUrl);
        open.run = None;

        let p = preview(&open, &event("pr.created"));
        assert!(p.matched && p.reason.is_none());
        assert_eq!(p.error.as_deref(), Some("event has no url"));

        let mut e = event("pr.created");
        e.url = Some("HTTPS://example.com/a".into());
        assert_eq!(
            preview(&open, &e).open_url.as_deref(),
            Some("https://example.com/a")
        );
        e.url = Some("file:///etc/passwd".into());
        let bad = preview(&open, &e);
        assert!(bad.open_url.is_none());
        assert_eq!(bad.error.as_deref(), Some("refusing to open file url"));
    }
}
