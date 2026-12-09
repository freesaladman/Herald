//! Provider factory and per-connection shared state for status pages.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use futures_util::future::BoxFuture;
use globset::{GlobBuilder, GlobMatcher};
use herald_core::config::{ConfigError, ConnectionConfig};
use herald_core::event::event_types as ev;
use herald_core::provider::{
    AuthMethodSpec, Connection, FieldKind, FieldSpec, Identity, ProviderError, ProviderFactory,
    RemoteRepo, Source, SourceInfo, Tier,
};
use herald_core::secrets::SecretStore;
use url::{Host, Url};

use crate::client::StatusPageClient;
use crate::components::ComponentsSource;
use crate::incidents::IncidentsSource;

const KIND: &str = "statuspage";
const AUTH_NONE: &str = "none";

pub struct StatusPageProviderFactory;

/// Impact as the page reports it, ordered from least to most severe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Impact {
    None,
    Minor,
    Major,
    Critical,
}

impl Impact {
    pub fn parse(s: &str) -> Option<Impact> {
        match s {
            "none" => Some(Impact::None),
            "minor" => Some(Impact::Minor),
            "major" => Some(Impact::Major),
            "critical" => Some(Impact::Critical),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Impact::None => "none",
            Impact::Minor => "minor",
            Impact::Major => "major",
            Impact::Critical => "critical",
        }
    }

    /// Unknown strings count as `none`.
    pub fn of_incident(s: &str) -> Impact {
        Impact::parse(s).unwrap_or(Impact::None)
    }

    pub fn of_component_status(s: &str) -> Impact {
        match s {
            "degraded_performance" => Impact::Minor,
            "partial_outage" => Impact::Major,
            "major_outage" => Impact::Critical,
            _ => Impact::None,
        }
    }
}

fn string_list_setting(cfg: &ConnectionConfig, key: &str) -> Result<Vec<String>, String> {
    let Some(v) = cfg.settings.get(key) else {
        return Ok(Vec::new());
    };
    v.as_array()
        .and_then(|a| {
            a.iter()
                .map(|p| p.as_str().map(|s| s.trim().to_string()))
                .collect::<Option<Vec<_>>>()
        })
        .map(|l| l.into_iter().filter(|s| !s.is_empty()).collect())
        .ok_or_else(|| format!("{key} must be an array of strings"))
}

fn base_url_setting(cfg: &ConnectionConfig) -> Result<String, String> {
    let raw = match cfg.settings.get("base_url") {
        None => return Err("base_url is required".into()),
        Some(v) => match v.as_str().map(str::trim) {
            Some(s) if !s.is_empty() => s,
            _ => return Err("base_url must be a non-empty string".into()),
        },
    };
    let url = Url::parse(raw).map_err(|_| "base_url must be a valid URL".to_string())?;
    if url.query().is_some() || url.fragment().is_some() {
        return Err("base_url must not include a query or fragment".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("base_url must not include credentials".into());
    }
    let loopback = match url.host() {
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => return Err("base_url must include a host".into()),
    };
    match url.scheme() {
        "https" => {}
        "http" if loopback => {}
        "http" => {
            return Err("base_url must use https (http is only allowed for localhost)".into());
        }
        _ => return Err("base_url must be an https URL".into()),
    }
    Ok(raw.trim_end_matches('/').to_string())
}

/// Component names or globs, matched case-insensitively.
#[derive(Debug, Clone, Default)]
pub struct ComponentFilter {
    matchers: Vec<GlobMatcher>,
}

impl ComponentFilter {
    pub fn new(patterns: &[String]) -> Result<Self, String> {
        let matchers = patterns
            .iter()
            .map(|p| {
                GlobBuilder::new(p)
                    .case_insensitive(true)
                    .build()
                    .map(|g| g.compile_matcher())
                    .map_err(|_| format!("components entry '{p}' is not a valid glob"))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { matchers })
    }

    pub fn is_empty(&self) -> bool {
        self.matchers.is_empty()
    }

    pub fn matches(&self, name: &str) -> bool {
        self.matchers.is_empty() || self.matchers.iter().any(|m| m.is_match(name))
    }
}

fn components_setting(cfg: &ConnectionConfig) -> Result<ComponentFilter, String> {
    ComponentFilter::new(&string_list_setting(cfg, "components")?)
}

fn min_impact_setting(cfg: &ConnectionConfig) -> Result<Impact, String> {
    let Some(v) = cfg.settings.get("min_impact") else {
        return Ok(Impact::None);
    };
    match v.as_str().map(str::trim) {
        Some("") => Ok(Impact::None),
        Some(s) => Impact::parse(s)
            .ok_or_else(|| "min_impact must be one of none, minor, major, critical".into()),
        None => Err("min_impact must be a string".into()),
    }
}

impl ProviderFactory for StatusPageProviderFactory {
    fn kind(&self) -> &'static str {
        KIND
    }

    fn secret_label(&self) -> &'static str {
        "None"
    }

    fn display_name(&self) -> &'static str {
        "Status page"
    }

    fn connection_fields(&self) -> Vec<FieldSpec> {
        vec![
            FieldSpec {
                key: "base_url".into(),
                label: "Status page URL".into(),
                kind: FieldKind::Text,
                required: true,
                placeholder: Some("https://status.example.com".into()),
                help: Some(
                    "A status page that serves the Statuspage JSON API (/api/v2/...)".into(),
                ),
                advanced: false,
            },
            FieldSpec {
                key: "components".into(),
                label: "Components".into(),
                kind: FieldKind::List,
                required: false,
                placeholder: Some("API*".into()),
                help: Some(
                    "Only these components (names or globs). Empty means all. Incidents that list no components are always kept."
                        .into(),
                ),
                advanced: false,
            },
            FieldSpec {
                key: "min_impact".into(),
                label: "Minimum impact".into(),
                kind: FieldKind::Text,
                required: false,
                placeholder: Some("none".into()),
                help: Some("Skip events below this impact: none, minor, major or critical".into()),
                advanced: true,
            },
        ]
    }

    fn default_bots(&self) -> Vec<String> {
        Vec::new()
    }

    fn auth_methods(&self) -> Vec<AuthMethodSpec> {
        vec![AuthMethodSpec {
            id: AUTH_NONE.into(),
            label: "No sign-in".into(),
            help: Some("Status pages are public".into()),
            secret: None,
        }]
    }

    fn validate(&self, cfg: &ConnectionConfig) -> Vec<ConfigError> {
        let mut errors = Vec::new();
        let mut note = |path: &str, r: Result<(), String>| {
            if let Err(m) = r {
                errors.push(ConfigError::new(path, m));
            }
        };
        note("base_url", base_url_setting(cfg).map(drop));
        note("components", components_setting(cfg).map(drop));
        note("min_impact", min_impact_setting(cfg).map(drop));
        let method = cfg.auth.method.trim();
        if !matches!(method, "" | AUTH_NONE) {
            errors.push(ConfigError::new(
                "auth.method",
                format!("unknown auth method '{method}', expected none"),
            ));
        }
        errors
    }

    fn connect(
        &self,
        cfg: &ConnectionConfig,
        _secrets: Arc<dyn SecretStore>,
    ) -> Result<Arc<dyn Connection>, ProviderError> {
        let config = ProviderError::Config;
        let base_url = base_url_setting(cfg).map_err(config)?;
        let components = components_setting(cfg).map_err(config)?;
        let min_impact = min_impact_setting(cfg).map_err(config)?;
        let client = Arc::new(StatusPageClient::new(&base_url)?);
        Ok(Arc::new(StatusPageConnection {
            id: cfg.id.clone(),
            shared: Arc::new(StatusPageShared {
                client,
                components,
                min_impact,
            }),
        }))
    }

    fn parse_remote(&self, _git_remote_url: &str) -> Option<RemoteRepo> {
        None
    }

    fn sources(&self) -> Vec<SourceInfo> {
        vec![
            SourceInfo {
                name: "incidents",
                tier: Tier::Fast,
                event_types: vec![
                    ev::STATUS_INCIDENT_OPENED,
                    ev::STATUS_INCIDENT_UPDATED,
                    ev::STATUS_INCIDENT_RESOLVED,
                ],
            },
            SourceInfo {
                name: "components",
                tier: Tier::Fast,
                event_types: vec![ev::STATUS_COMPONENT_CHANGED],
            },
        ]
    }
}

/// State every source of one connection shares.
pub struct StatusPageShared {
    pub client: Arc<StatusPageClient>,
    pub components: ComponentFilter,
    pub min_impact: Impact,
}

pub struct StatusPageConnection {
    id: String,
    shared: Arc<StatusPageShared>,
}

impl StatusPageConnection {
    pub fn new(id: String, shared: Arc<StatusPageShared>) -> Self {
        Self { id, shared }
    }
}

fn host_of(base: &str) -> String {
    Url::parse(base)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| base.to_string())
}

impl Connection for StatusPageConnection {
    fn id(&self) -> &str {
        &self.id
    }

    fn provider(&self) -> &'static str {
        KIND
    }

    fn auth_method(&self) -> &str {
        AUTH_NONE
    }

    fn identify(&self) -> BoxFuture<'_, Result<Identity, ProviderError>> {
        Box::pin(async move {
            let host = host_of(self.shared.client.base_url());
            let name = self.shared.client.page_name().await.map_err(|e| match e {
                crate::client::StatusPageError::NotFound(_) => ProviderError::Config(format!(
                    "{host} does not look like a Statuspage-compatible status page"
                )),
                e => e.into(),
            })?;
            Ok(Identity {
                id: host.clone(),
                display_name: if name.is_empty() { host.clone() } else { name },
                unique_name: host,
                group_ids: Vec::new(),
            })
        })
    }

    fn server_time(&self) -> BoxFuture<'_, Result<DateTime<Utc>, ProviderError>> {
        Box::pin(async move { Ok(self.shared.client.server_time().await?) })
    }

    fn sources(&self) -> Vec<Box<dyn Source>> {
        vec![
            Box::new(IncidentsSource::new(self.shared.clone())),
            Box::new(ComponentsSource::new(self.shared.clone())),
        ]
    }

    fn credentials_changed(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use herald_core::config::Config;
    use herald_core::secrets::MemorySecretStore;
    use pretty_assertions::assert_eq;

    fn conn(extra: &str) -> ConnectionConfig {
        let toml = format!(
            "[[connections]]\nid = \"s1\"\nprovider = \"statuspage\"\nauth = {{ method = \"none\" }}\n{extra}"
        );
        Config::from_toml_str(&toml).unwrap().connections[0].clone()
    }

    fn errors(extra: &str) -> Vec<(String, String)> {
        StatusPageProviderFactory
            .validate(&conn(extra))
            .into_iter()
            .map(|e| (e.path, e.message))
            .collect()
    }

    #[test]
    fn accepts_a_minimal_and_a_full_config() {
        assert!(errors("base_url = \"https://status.example.com\"\n").is_empty());
        assert!(
            errors("base_url = \"http://localhost:8080/\"\ncomponents = [\"API*\", \"Web\"]\nmin_impact = \"minor\"\n")
                .is_empty()
        );
    }

    #[test]
    fn rejects_bad_base_urls() {
        for (extra, needle) in [
            ("", "required"),
            ("base_url = \"\"\n", "non-empty"),
            ("base_url = \"status.example.com\"\n", "valid URL"),
            ("base_url = \"http://status.example.com\"\n", "https"),
            ("base_url = \"ftp://status.example.com\"\n", "https"),
            ("base_url = \"https://status.example.com/?a=1\"\n", "query"),
            (
                "base_url = \"https://u:p@status.example.com\"\n",
                "credentials",
            ),
        ] {
            let errs = errors(extra);
            assert!(
                errs.iter()
                    .any(|(p, m)| p == "base_url" && m.contains(needle)),
                "{extra}: {errs:?}"
            );
        }
    }

    #[test]
    fn rejects_bad_components_impact_and_auth() {
        let errs = errors(
            "base_url = \"https://status.example.com\"\ncomponents = [\"[\"]\nmin_impact = \"huge\"\n",
        );
        let paths: Vec<&str> = errs.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths, vec!["components", "min_impact"]);
        let errs = errors("base_url = \"https://status.example.com\"\ncomponents = \"API\"\n");
        assert_eq!(errs[0].1, "components must be an array of strings");
        let toml = "[[connections]]\nid = \"s1\"\nprovider = \"statuspage\"\nauth = { method = \"token\" }\nbase_url = \"https://status.example.com\"\n";
        let cfg = Config::from_toml_str(toml).unwrap().connections[0].clone();
        let errs = StatusPageProviderFactory.validate(&cfg);
        assert_eq!(errs[0].path, "auth.method");
    }

    #[test]
    fn component_filter_matches_globs_case_insensitively() {
        let f = ComponentFilter::new(&["api*".into(), "Web".into()]).unwrap();
        assert!(f.matches("API Gateway"));
        assert!(f.matches("web"));
        assert!(!f.matches("Database"));
        assert!(ComponentFilter::default().matches("anything"));
    }

    #[test]
    fn impact_ordering_and_mapping() {
        assert!(Impact::Critical > Impact::Major && Impact::Major > Impact::Minor);
        assert_eq!(Impact::of_component_status("partial_outage"), Impact::Major);
        assert_eq!(Impact::of_component_status("operational"), Impact::None);
        assert_eq!(Impact::of_incident("bogus"), Impact::None);
    }

    #[test]
    fn connects_without_secrets() {
        let c = StatusPageProviderFactory
            .connect(
                &conn("base_url = \"https://status.example.com\"\n"),
                Arc::new(MemorySecretStore::new()),
            )
            .unwrap();
        assert_eq!(c.provider(), "statuspage");
        assert_eq!(c.auth_method(), "none");
        assert_eq!(c.sources().len(), 2);
    }
}
