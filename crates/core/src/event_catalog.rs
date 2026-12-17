//! The event types a provider can emit, with a connection's settings applied.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::config::{Config, EventSetting, resolve_level};
use crate::event::Category;
use crate::hooks::matcher::type_matches;
use crate::provider::{ProviderFactory, ProviderRegistry};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventTypeInfo {
    #[serde(rename = "type")]
    pub event_type: String,
    /// Prefix before the first '.'.
    pub category: String,
    /// Source names that emit it, in factory order.
    pub sources: Vec<String>,
    /// Configured value (off, ignore, pane, alert); None when unset or no connection.
    pub setting: Option<String>,
    /// Category resolution alone (connection notify when a connection is given, then global;
    /// via_group false); "alert" without a category.
    pub default_level: String,
    /// Global notify rules whose `on` globs match the type (their `match` is ignored).
    pub rule_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventCatalogue {
    pub provider: String,
    pub connection_id: Option<String>,
    /// Every type the provider declares, sorted by type. Core types are not included.
    pub types: Vec<EventTypeInfo>,
    /// Sources paused by the connection's saved settings, in factory order; empty without a connection.
    pub paused_sources: Vec<String>,
}

/// None for an unknown provider, or a connection id that is missing or of another provider.
pub fn event_types_for(
    config: &Config,
    registry: &ProviderRegistry,
    provider: &str,
    connection_id: Option<&str>,
) -> Option<EventCatalogue> {
    let factory = registry.get(provider)?;
    let connection = match connection_id {
        Some(id) => Some(
            config
                .connections
                .iter()
                .find(|c| c.id == id && c.provider == provider)?,
        ),
        None => None,
    };

    let mut by_type: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
    for source in factory.sources() {
        for t in source.event_types {
            let sources = by_type.entry(t).or_default();
            if !sources.iter().any(|s| s == source.name) {
                sources.push(source.name.to_string());
            }
        }
    }

    let types = by_type
        .into_iter()
        .map(|(t, sources)| {
            let category = Category::of(t);
            let level = category
                .map(|c| resolve_level(&config.notify, connection.map(|c| &c.notify), c, false))
                .map_or("alert", |l| l.as_str());
            EventTypeInfo {
                event_type: t.to_string(),
                category: t.split('.').next().unwrap_or(t).to_string(),
                sources,
                setting: connection.and_then(|c| c.events.get(t).cloned()),
                default_level: level.to_string(),
                rule_count: config
                    .notify
                    .rules
                    .iter()
                    .filter(|r| type_matches(&r.on, t))
                    .count() as u32,
            }
        })
        .collect();

    let paused_sources = connection
        .map(|c| paused_sources(factory.as_ref(), &c.events))
        .unwrap_or_default()
        .into_iter()
        .map(String::from)
        .collect();

    Some(EventCatalogue {
        provider: provider.to_string(),
        connection_id: connection_id.map(String::from),
        types,
        paused_sources,
    })
}

/// Sources to skip: a source that declares at least one type, all of whose types are off, and
/// no source reading from it (per `source_dependencies`, transitively) is still active.
/// Order of `factory.sources()`.
pub fn paused_sources(
    factory: &dyn ProviderFactory,
    events: &BTreeMap<String, String>,
) -> Vec<&'static str> {
    let sources = factory.sources();
    let all_off = |types: &[&'static str]| {
        !types.is_empty()
            && types.iter().all(|t| {
                events.get(*t).and_then(|v| EventSetting::parse(v)) == Some(EventSetting::Off)
            })
    };
    let mut active: BTreeSet<&'static str> = sources
        .iter()
        .filter(|s| !all_off(&s.event_types))
        .map(|s| s.name)
        .collect();

    let deps = factory.source_dependencies();
    loop {
        let revived: Vec<&'static str> = deps
            .iter()
            .filter(|(reader, producer)| active.contains(reader) && !active.contains(producer))
            .map(|(_, producer)| *producer)
            .collect();
        if revived.is_empty() {
            break;
        }
        active.extend(revived);
    }

    sources
        .iter()
        .map(|s| s.name)
        .filter(|n| !active.contains(n))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::config::{ConnectionConfig, NotifyRule};
    use crate::provider::Tier;
    use crate::testing::{FakeProvider, FakeProviderFactory};

    fn fake() -> FakeProvider {
        let p = FakeProvider::new();
        p.add_source("prs", Tier::Pr);
        p.add_source("branches", Tier::Fast);
        p.set_event_types("prs", &["pr.opened", "pr.merged", "status.changed"]);
        p.set_event_types("branches", &["branch.pushed", "status.changed"]);
        p
    }

    fn registry(p: &FakeProvider) -> ProviderRegistry {
        ProviderRegistry::new(vec![Arc::new(FakeProviderFactory::new(p.clone()))])
    }

    fn conn(id: &str, provider: &str) -> ConnectionConfig {
        ConnectionConfig {
            id: id.into(),
            provider: provider.into(),
            enabled: true,
            auth: Default::default(),
            bots: Vec::new(),
            notify: Default::default(),
            events: Default::default(),
            settings: Default::default(),
        }
    }

    fn events(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn paused(p: &FakeProvider, pairs: &[(&str, &str)]) -> Vec<&'static str> {
        paused_sources(&FakeProviderFactory::new(p.clone()), &events(pairs))
    }

    #[test]
    fn catalogue_without_connection_uses_global_defaults() {
        let p = fake();
        let mut config = Config::default();
        config.notify.levels.insert("pr".into(), "pane".into());
        config.notify.rules.push(NotifyRule {
            on: vec!["branch.*".into()],
            level: "alert".into(),
            ..Default::default()
        });
        let cat = event_types_for(&config, &registry(&p), "fake", None).unwrap();

        assert_eq!(cat.connection_id, None);
        assert!(cat.paused_sources.is_empty());
        let names: Vec<_> = cat.types.iter().map(|t| t.event_type.as_str()).collect();
        assert_eq!(
            names,
            ["branch.pushed", "pr.merged", "pr.opened", "status.changed"]
        );
        let pr = &cat.types[1];
        assert_eq!(pr.category, "pr");
        assert_eq!(pr.setting, None);
        assert_eq!(pr.default_level, "pane");
        assert_eq!(pr.rule_count, 0);
        let branch = &cat.types[0];
        assert_eq!(branch.default_level, "alert");
        assert_eq!(branch.rule_count, 1);
    }

    #[test]
    fn catalogue_with_connection_applies_settings_and_notify() {
        let p = fake();
        let mut config = Config::default();
        config.notify.levels.insert("pr".into(), "pane".into());
        let mut c = conn("c1", "fake");
        c.notify.levels.insert("pr".into(), "ignore".into());
        c.events = events(&[("pr.opened", "alert"), ("branch.pushed", "off")]);
        config.connections.push(c);

        let cat = event_types_for(&config, &registry(&p), "fake", Some("c1")).unwrap();
        assert_eq!(cat.connection_id.as_deref(), Some("c1"));
        let by = |t: &str| cat.types.iter().find(|i| i.event_type == t).unwrap();
        assert_eq!(by("pr.opened").setting.as_deref(), Some("alert"));
        assert_eq!(by("pr.opened").default_level, "ignore");
        assert_eq!(by("pr.merged").setting, None);
        assert_eq!(by("branch.pushed").setting.as_deref(), Some("off"));
        assert!(cat.paused_sources.is_empty());
    }

    #[test]
    fn catalogue_reports_paused_sources_and_shared_types_once() {
        let p = fake();
        let mut config = Config::default();
        let mut c = conn("c1", "fake");
        c.events = events(&[("branch.pushed", "off"), ("status.changed", "off")]);
        config.connections.push(c);

        let cat = event_types_for(&config, &registry(&p), "fake", Some("c1")).unwrap();
        assert_eq!(cat.paused_sources, ["branches"]);
        let shared: Vec<_> = cat
            .types
            .iter()
            .filter(|t| t.event_type == "status.changed")
            .collect();
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].sources, ["prs", "branches"]);
    }

    #[test]
    fn catalogue_is_none_for_unknown_provider_or_foreign_connection() {
        let p = fake();
        let mut config = Config::default();
        config.connections.push(conn("c1", "other"));
        let reg = registry(&p);

        assert!(event_types_for(&config, &reg, "nope", None).is_none());
        assert!(event_types_for(&config, &reg, "fake", Some("c1")).is_none());
        assert!(event_types_for(&config, &reg, "fake", Some("missing")).is_none());
    }

    #[test]
    fn paused_needs_every_declared_type_off() {
        let p = fake();
        assert_eq!(
            paused(&p, &[("branch.pushed", "off"), ("status.changed", "off")]),
            ["branches"]
        );
        assert!(paused(&p, &[("branch.pushed", "off")]).is_empty());
        assert!(
            paused(
                &p,
                &[("branch.pushed", "ignore"), ("status.changed", "off")]
            )
            .is_empty()
        );
    }

    #[test]
    fn source_without_declared_types_is_never_paused() {
        let p = fake();
        p.add_source("misc", Tier::Slow);
        assert!(paused(&p, &[]).is_empty());
        assert_eq!(
            paused(
                &p,
                &[
                    ("pr.opened", "off"),
                    ("pr.merged", "off"),
                    ("status.changed", "off")
                ]
            ),
            ["prs"]
        );
    }

    #[test]
    fn shared_type_off_pauses_only_sources_with_all_types_off() {
        let p = fake();
        let all = [
            ("pr.opened", "off"),
            ("pr.merged", "off"),
            ("branch.pushed", "off"),
            ("status.changed", "off"),
        ];
        assert_eq!(paused(&p, &all), ["prs", "branches"]);
        assert_eq!(paused(&p, &all[..3]), Vec::<&str>::new());
    }

    #[test]
    fn dependency_keeps_producer_active() {
        let p = fake();
        p.set_source_dependencies(&[("branches", "prs")]);
        let prs_off = [
            ("pr.opened", "off"),
            ("pr.merged", "off"),
            ("status.changed", "off"),
        ];
        assert!(paused(&p, &prs_off).is_empty());

        let both_off = [
            ("pr.opened", "off"),
            ("pr.merged", "off"),
            ("branch.pushed", "off"),
            ("status.changed", "off"),
        ];
        assert_eq!(paused(&p, &both_off), ["prs", "branches"]);
    }

    #[test]
    fn dependency_chain_is_transitive() {
        let p = FakeProvider::new();
        for (name, ty) in [("a", "x.a"), ("b", "x.b"), ("c", "x.c")] {
            p.add_source(name, Tier::Fast);
            p.set_event_types(name, &[ty]);
        }
        p.set_source_dependencies(&[("c", "b"), ("b", "a")]);

        assert!(paused(&p, &[("x.a", "off"), ("x.b", "off")]).is_empty());
        assert_eq!(
            paused(&p, &[("x.a", "off"), ("x.b", "off"), ("x.c", "off")]),
            ["a", "b", "c"]
        );
        assert_eq!(paused(&p, &[("x.c", "off")]), ["c"]);
    }
}
