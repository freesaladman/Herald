//! Provider factory and per-connection shared state for Sentry.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use futures_util::future::BoxFuture;
use herald_core::config::{ConfigError, ConnectionConfig};
use herald_core::event::event_types as ev;
use herald_core::provider::{
    AuthMethodSpec, Connection, FieldKind, FieldSpec, Identity, ProviderError, ProviderFactory,
    RemoteRepo, ScopeOption, SecretSpec, Source, SourceInfo, Tier,
};
use herald_core::secrets::SecretStore;
use tokio::sync::Mutex;
use url::{Host, Url};

use crate::client::{Project, SentryClient};
use crate::issues::IssuesSource;

const KIND: &str = "sentry";
const DEFAULT_BASE_URL: &str = "https://sentry.io";
const PROJECTS_TTL: Duration = Duration::from_secs(600);

pub struct SentryProviderFactory;

/// Issue severity, ordered from least to most severe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MinLevel {
    Debug,
    Info,
    Warning,
    Error,
    Fatal,
}

impl MinLevel {
    const ALL: [MinLevel; 5] = [
        MinLevel::Debug,
        MinLevel::Info,
        MinLevel::Warning,
        MinLevel::Error,
        MinLevel::Fatal,
    ];

    pub fn parse(s: &str) -> Option<MinLevel> {
        Self::ALL.into_iter().find(|l| l.as_str() == s)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            MinLevel::Debug => "debug",
            MinLevel::Info => "info",
            MinLevel::Warning => "warning",
            MinLevel::Error => "error",
            MinLevel::Fatal => "fatal",
        }
    }

    /// This level and every more severe one, least severe first.
    pub fn levels_at_or_above(self) -> Vec<&'static str> {
        Self::ALL
            .into_iter()
            .filter(|l| *l >= self)
            .map(MinLevel::as_str)
            .collect()
    }

    /// Whether an issue level string is at or above this level. Unknown levels do not pass.
    pub fn admits(self, level: &str) -> bool {
        MinLevel::parse(level).is_some_and(|l| l >= self)
    }
}

/// `^[A-Za-z0-9][A-Za-z0-9_-]*$`
fn is_valid_organization(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

fn organization_setting(cfg: &ConnectionConfig) -> Result<String, String> {
    match cfg.settings.get("organization") {
        None => Err("organization is required".into()),
        Some(v) => match v.as_str().map(str::trim) {
            Some(s) if is_valid_organization(s) => Ok(s.to_string()),
            Some(s) if !s.is_empty() => Err(
                "organization may only contain letters, digits, '_' and '-', and must start with a letter or digit"
                    .into(),
            ),
            _ => Err("organization must be a non-empty string".into()),
        },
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

/// Tag filters such as `third_party:true`; each one becomes a negated term in the issue queries.
fn exclude_tags_setting(cfg: &ConnectionConfig) -> Result<Vec<String>, String> {
    let tags = string_list_setting(cfg, "exclude_tags")
        .map_err(|_| "exclude_tags must be an array of strings".to_string())?;
    for t in &tags {
        let ok = t.split_once(':').is_some_and(|(k, v)| {
            !k.is_empty() && !v.is_empty() && !t.chars().any(|c| c.is_whitespace() || c == '"')
        });
        if !ok {
            return Err(format!(
                "exclude_tags entry '{t}' must look like key:value, without spaces or quotes"
            ));
        }
    }
    Ok(tags)
}

fn min_level_setting(cfg: &ConnectionConfig) -> Result<MinLevel, String> {
    let Some(v) = cfg.settings.get("min_level") else {
        return Ok(MinLevel::Error);
    };
    match v.as_str().map(str::trim) {
        Some("") => Ok(MinLevel::Error),
        Some(s) => MinLevel::parse(s)
            .ok_or_else(|| "min_level must be one of debug, info, warning, error, fatal".into()),
        None => Err("min_level must be a string".into()),
    }
}

fn base_url_setting(cfg: &ConnectionConfig) -> Result<String, String> {
    let Some(v) = cfg.settings.get("base_url") else {
        return Ok(DEFAULT_BASE_URL.into());
    };
    let Some(raw) = v.as_str().map(str::trim) else {
        return Err("base_url must be a string".into());
    };
    if raw.is_empty() {
        return Ok(DEFAULT_BASE_URL.into());
    }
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

impl ProviderFactory for SentryProviderFactory {
    fn kind(&self) -> &'static str {
        KIND
    }

    fn secret_label(&self) -> &'static str {
        "Auth token"
    }

    fn display_name(&self) -> &'static str {
        "Sentry"
    }

    fn connection_fields(&self) -> Vec<FieldSpec> {
        vec![
            FieldSpec {
                key: "organization".into(),
                label: "Organization".into(),
                kind: FieldKind::Text,
                required: true,
                placeholder: Some("my-org".into()),
                help: Some("Organization slug".into()),
                advanced: false,
            },
            FieldSpec {
                key: "base_url".into(),
                label: "Server URL".into(),
                kind: FieldKind::Text,
                required: false,
                placeholder: Some(DEFAULT_BASE_URL.into()),
                help: Some(
                    "Leave empty for sentry.io; set for self-hosted or a regional host such as https://de.sentry.io"
                        .into(),
                ),
                advanced: false,
            },
            FieldSpec {
                key: "projects".into(),
                label: "Projects".into(),
                kind: FieldKind::Scope,
                required: false,
                placeholder: None,
                help: Some(
                    "Projects to watch. Leave all unticked to watch every project you can see."
                        .into(),
                ),
                advanced: false,
            },
            FieldSpec {
                key: "environments".into(),
                label: "Environments".into(),
                kind: FieldKind::List,
                required: false,
                placeholder: None,
                help: Some(
                    "Only issues seen in these environments, e.g. production. Empty means all."
                        .into(),
                ),
                advanced: true,
            },
            FieldSpec {
                key: "exclude_tags".into(),
                label: "Excluded tags".into(),
                kind: FieldKind::List,
                required: false,
                placeholder: Some("third_party:true".into()),
                help: Some("Skip issues carrying any of these key:value tags".into()),
                advanced: true,
            },
            FieldSpec {
                key: "min_level".into(),
                label: "Minimum level".into(),
                kind: FieldKind::Text,
                required: false,
                placeholder: Some("error".into()),
                help: Some("Issues below this level are skipped".into()),
                advanced: true,
            },
        ]
    }

    fn default_bots(&self) -> Vec<String> {
        Vec::new()
    }

    fn auth_methods(&self) -> Vec<AuthMethodSpec> {
        vec![AuthMethodSpec {
            id: "token".into(),
            label: "User auth token".into(),
            help: None,
            secret: Some(SecretSpec {
                label: "Auth token".into(),
                help: Some("A user auth token with org:read, project:read and event:read".into()),
            }),
        }]
    }

    fn validate(&self, cfg: &ConnectionConfig) -> Vec<ConfigError> {
        let mut errors = Vec::new();
        let mut note = |path: &str, r: Result<(), String>| {
            if let Err(m) = r {
                errors.push(ConfigError::new(path, m));
            }
        };
        note("organization", organization_setting(cfg).map(drop));
        note("base_url", base_url_setting(cfg).map(drop));
        note("projects", string_list_setting(cfg, "projects").map(drop));
        note(
            "environments",
            string_list_setting(cfg, "environments").map(drop),
        );
        note("exclude_tags", exclude_tags_setting(cfg).map(drop));
        note("min_level", min_level_setting(cfg).map(drop));
        if !matches!(cfg.auth.method.trim(), "" | "token") {
            errors.push(ConfigError::new(
                "auth.method",
                format!(
                    "unknown auth method '{}', expected token",
                    cfg.auth.method.trim()
                ),
            ));
        }
        errors
    }

    fn connect(
        &self,
        cfg: &ConnectionConfig,
        secrets: Arc<dyn SecretStore>,
    ) -> Result<Arc<dyn Connection>, ProviderError> {
        let config = ProviderError::Config;
        let organization = organization_setting(cfg).map_err(config)?;
        let base_url = base_url_setting(cfg).map_err(config)?;
        let projects = string_list_setting(cfg, "projects").map_err(config)?;
        let environments = string_list_setting(cfg, "environments").map_err(config)?;
        let exclude_tags = exclude_tags_setting(cfg).map_err(config)?;
        let min_level = min_level_setting(cfg).map_err(config)?;
        let client = Arc::new(SentryClient::new(
            &base_url,
            &organization,
            &cfg.id,
            secrets,
        )?);
        Ok(Arc::new(SentryConnection::new(
            cfg.id.clone(),
            SentryShared::new(
                client,
                organization,
                projects,
                environments,
                exclude_tags,
                min_level,
            ),
        )))
    }

    fn parse_remote(&self, _git_remote_url: &str) -> Option<RemoteRepo> {
        None
    }

    fn sources(&self) -> Vec<SourceInfo> {
        vec![SourceInfo {
            name: "issues",
            tier: Tier::Fast,
            event_types: vec![ev::ISSUE_NEW, ev::ISSUE_REGRESSED],
        }]
    }
}

/// Configured project slugs resolved against the organization's projects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedProjects {
    /// No slugs configured: watch every accessible project.
    All,
    /// Numeric ids of the configured slugs that exist.
    Ids(Vec<String>),
    /// Slugs were configured but none exist; the source should poll nothing.
    NoneResolved,
}

/// State every source of one connection shares.
pub struct SentryShared {
    pub client: Arc<SentryClient>,
    pub organization: String,
    /// Configured project slugs; empty means all projects.
    pub configured_projects: Vec<String>,
    /// Empty means all environments.
    pub environments: Vec<String>,
    /// `key:value` tags whose issues are skipped.
    pub exclude_tags: Vec<String>,
    pub min_level: MinLevel,
    projects_ttl: Duration,
    projects_cache: Mutex<Option<(Instant, Vec<Project>)>>,
}

impl SentryShared {
    pub fn new(
        client: Arc<SentryClient>,
        organization: String,
        configured_projects: Vec<String>,
        environments: Vec<String>,
        exclude_tags: Vec<String>,
        min_level: MinLevel,
    ) -> Arc<Self> {
        Self::with_ttl(
            client,
            organization,
            configured_projects,
            environments,
            exclude_tags,
            min_level,
            PROJECTS_TTL,
        )
    }

    fn with_ttl(
        client: Arc<SentryClient>,
        organization: String,
        configured_projects: Vec<String>,
        environments: Vec<String>,
        exclude_tags: Vec<String>,
        min_level: MinLevel,
        projects_ttl: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            client,
            organization,
            configured_projects,
            environments,
            exclude_tags,
            min_level,
            projects_ttl,
            projects_cache: Mutex::new(None),
        })
    }

    /// Every project in the organization, cached for the TTL.
    async fn all_projects(&self) -> Result<Vec<Project>, ProviderError> {
        let mut cache = self.projects_cache.lock().await;
        if let Some((at, list)) = cache.as_ref()
            && at.elapsed() < self.projects_ttl
        {
            return Ok(list.clone());
        }
        let list = self.client.projects().await?;
        *cache = Some((Instant::now(), list.clone()));
        Ok(list)
    }

    /// Resolves the configured slugs to project ids; unknown slugs are warned about and skipped.
    pub async fn resolve_project_ids(&self) -> Result<ResolvedProjects, ProviderError> {
        if self.configured_projects.is_empty() {
            return Ok(ResolvedProjects::All);
        }
        let all = self.all_projects().await?;
        let mut ids = Vec::new();
        for slug in &self.configured_projects {
            match all.iter().find(|p| p.slug.eq_ignore_ascii_case(slug)) {
                Some(p) => {
                    if !ids.contains(&p.id) {
                        ids.push(p.id.clone());
                    }
                }
                None => tracing::warn!(project = %slug, "configured project not found"),
            }
        }
        Ok(if ids.is_empty() {
            ResolvedProjects::NoneResolved
        } else {
            ResolvedProjects::Ids(ids)
        })
    }
}

/// Slugs are the stored value: `SentryShared::resolve_project_ids` matches config entries by slug.
fn project_scopes(projects: Vec<Project>) -> Vec<ScopeOption> {
    let mut options: Vec<ScopeOption> = projects
        .into_iter()
        .map(|p| ScopeOption {
            name: if p.name.is_empty() {
                p.slug.clone()
            } else {
                p.name
            },
            id: p.slug,
        })
        .collect();
    options.sort_by_key(|o| o.name.to_lowercase());
    options
}

pub struct SentryConnection {
    id: String,
    shared: Arc<SentryShared>,
}

impl SentryConnection {
    pub fn new(id: String, shared: Arc<SentryShared>) -> Self {
        Self { id, shared }
    }

    pub fn shared(&self) -> &Arc<SentryShared> {
        &self.shared
    }
}

impl Connection for SentryConnection {
    fn id(&self) -> &str {
        &self.id
    }

    fn provider(&self) -> &'static str {
        KIND
    }

    fn auth_method(&self) -> &str {
        "token"
    }

    fn identify(&self) -> BoxFuture<'_, Result<Identity, ProviderError>> {
        Box::pin(async move { Ok(self.shared.client.identify().await?) })
    }

    fn server_time(&self) -> BoxFuture<'_, Result<DateTime<Utc>, ProviderError>> {
        Box::pin(async move { Ok(self.shared.client.server_time().await?) })
    }

    fn sources(&self) -> Vec<Box<dyn Source>> {
        vec![Box::new(IssuesSource::new(self.shared.clone()))]
    }

    fn credentials_changed(&self) {}

    fn list_scopes<'a>(
        &'a self,
        field_key: &'a str,
    ) -> BoxFuture<'a, Result<Vec<ScopeOption>, ProviderError>> {
        Box::pin(async move {
            if field_key != "projects" {
                return Err(ProviderError::Config(format!(
                    "unknown scope field {field_key}"
                )));
            }
            Ok(project_scopes(self.shared.client.projects().await?))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use herald_core::config::Config;
    use herald_core::provider::ProviderRegistry;
    use herald_core::secrets::MemorySecretStore;
    use pretty_assertions::assert_eq;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const PROJECTS: &str = "/api/0/organizations/contoso/projects/";

    fn conn(extra: &str, auth: &str) -> ConnectionConfig {
        let text = format!(
            "[[connections]]\nid = \"c1\"\nprovider = \"sentry\"\nauth = {{ method = \"{auth}\" }}\n{extra}\n"
        );
        Config::from_toml_str(&text).unwrap().connections.remove(0)
    }

    fn paths(errors: Vec<ConfigError>) -> Vec<String> {
        errors.into_iter().map(|e| e.path).collect()
    }

    fn secrets() -> Arc<dyn SecretStore> {
        let s = MemorySecretStore::new();
        s.set("c1", "token").unwrap();
        Arc::new(s)
    }

    fn connect(server: &MockServer, extra: &str) -> Arc<dyn Connection> {
        let cfg = conn(
            &format!(
                "organization = \"contoso\"\nbase_url = \"{}\"\n{extra}",
                server.uri()
            ),
            "token",
        );
        SentryProviderFactory.connect(&cfg, secrets()).unwrap()
    }

    fn shared(server: &MockServer, slugs: &[&str], ttl: Duration) -> Arc<SentryShared> {
        let client =
            Arc::new(SentryClient::new(&server.uri(), "contoso", "c1", secrets()).unwrap());
        SentryShared::with_ttl(
            client,
            "contoso".into(),
            slugs.iter().map(|s| s.to_string()).collect(),
            Vec::new(),
            Vec::new(),
            MinLevel::Error,
            ttl,
        )
    }

    async fn mount_projects(server: &MockServer, expect: u64) {
        Mock::given(method("GET"))
            .and(path(PROJECTS))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id": "12", "slug": "project-two", "name": "alpha"},
                {"id": "11", "slug": "project-one", "name": "Zulu"},
                {"id": "13", "slug": "project-three", "name": "Mike"}
            ])))
            .expect(expect)
            .mount(server)
            .await;
    }

    #[test]
    fn descriptor_declares_fields_auth_and_source() {
        let reg = ProviderRegistry::new(vec![Arc::new(SentryProviderFactory)]);
        let json = serde_json::to_value(reg.descriptors()).unwrap();
        let d = &json[0];
        assert_eq!(d["kind"], "sentry");
        assert_eq!(d["displayName"], "Sentry");
        let fields: Vec<(&str, &str, bool, bool)> = d["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["key"].as_str().unwrap(),
                    f["kind"].as_str().unwrap(),
                    f["required"].as_bool().unwrap(),
                    f["advanced"].as_bool().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            fields,
            [
                ("organization", "text", true, false),
                ("base_url", "text", false, false),
                ("projects", "scope", false, false),
                ("environments", "list", false, true),
                ("exclude_tags", "list", false, true),
                ("min_level", "text", false, true),
            ]
        );
        assert_eq!(d["authMethods"].as_array().unwrap().len(), 1);
        assert_eq!(d["authMethods"][0]["id"], "token");
        assert_eq!(
            SentryProviderFactory.sources(),
            [SourceInfo {
                name: "issues",
                tier: Tier::Fast,
                event_types: vec![ev::ISSUE_NEW, ev::ISSUE_REGRESSED],
            }]
        );
        assert!(SentryProviderFactory.default_bots().is_empty());
        assert_eq!(
            SentryProviderFactory.parse_remote("git@example.com:a/b"),
            None
        );
    }

    #[test]
    fn validate_checks_each_setting() {
        let f = SentryProviderFactory;
        assert!(
            f.validate(&conn("organization = \"contoso\"", "token"))
                .is_empty()
        );
        assert!(
            f.validate(&conn("organization = \"my_org-1\"", ""))
                .is_empty()
        );
        assert_eq!(paths(f.validate(&conn("", "token"))), ["organization"]);
        for bad in ["a/b", "-lead", "my.org", "a b", " ", "a?x=1"] {
            assert_eq!(
                paths(f.validate(&conn(&format!("organization = \"{bad}\""), "token"))),
                ["organization"],
                "{bad}"
            );
        }
        let base = "organization = \"contoso\"\n";
        assert_eq!(
            paths(f.validate(&conn(&format!("{base}projects = \"a\""), "token"))),
            ["projects"]
        );
        assert_eq!(
            paths(f.validate(&conn(&format!("{base}environments = [1]"), "token"))),
            ["environments"]
        );
        assert!(
            f.validate(&conn(
                &format!("{base}projects = [\"project-one\"]\nenvironments = [\"production\"]"),
                "token"
            ))
            .is_empty()
        );
        assert_eq!(paths(f.validate(&conn(base, "pat"))), ["auth.method"]);
    }

    #[test]
    fn validate_min_level_and_base_url() {
        let f = SentryProviderFactory;
        let check = |extra: &str| {
            paths(f.validate(&conn(
                &format!("organization = \"contoso\"\n{extra}"),
                "token",
            )))
        };
        for ok in ["debug", "info", "warning", "error", "fatal", ""] {
            assert!(check(&format!("min_level = \"{ok}\"")).is_empty(), "{ok}");
        }
        for bad in ["warn", "Error", "critical"] {
            assert_eq!(
                check(&format!("min_level = \"{bad}\"")),
                ["min_level"],
                "{bad}"
            );
        }
        assert_eq!(check("min_level = 3"), ["min_level"]);
        for ok in [
            "https://sentry.io",
            "https://de.sentry.io/",
            "https://sentry.example.com:9000",
            "http://localhost:9000",
            "http://127.0.0.1:8080",
            "http://[::1]:8080",
            "",
        ] {
            assert!(check(&format!("base_url = \"{ok}\"")).is_empty(), "{ok}");
        }
        for bad in [
            "http://sentry.example.com",
            "ftp://sentry.example.com",
            "sentry.io",
            "not a url",
            "https://",
            "https://sentry.io?x=1",
            "https://sentry.io/#frag",
            "https://user:pw@sentry.io",
            "https://user@sentry.io",
        ] {
            assert_eq!(
                check(&format!("base_url = \"{bad}\"")),
                ["base_url"],
                "{bad}"
            );
        }
        assert_eq!(check("base_url = 4"), ["base_url"]);
    }

    #[test]
    fn min_level_lists_levels_at_or_above() {
        assert_eq!(MinLevel::Error.levels_at_or_above(), ["error", "fatal"]);
        assert_eq!(MinLevel::Fatal.levels_at_or_above(), ["fatal"]);
        assert_eq!(MinLevel::Debug.levels_at_or_above().len(), 5);
        assert!(MinLevel::Warning.admits("error"));
        assert!(!MinLevel::Warning.admits("info"));
        assert!(!MinLevel::Debug.admits("sample"));
    }

    #[test]
    fn connect_applies_defaults_and_rejects_bad_settings() {
        let f = SentryProviderFactory;
        let c = f
            .connect(&conn("organization = \"contoso\"", "token"), secrets())
            .unwrap();
        assert_eq!(c.id(), "c1");
        assert_eq!(c.provider(), "sentry");
        assert_eq!(c.auth_method(), "token");
        assert_eq!(c.sources().len(), 1);
        let err = f.connect(&conn("organization = \"a/b\"", "token"), secrets());
        assert!(matches!(err, Err(ProviderError::Config(_))));

        let cfg = conn("organization = \"contoso\"", "token");
        assert_eq!(base_url_setting(&cfg).unwrap(), "https://sentry.io");
        assert_eq!(min_level_setting(&cfg).unwrap(), MinLevel::Error);
        let cfg = conn(
            "organization = \"contoso\"\nbase_url = \"https://de.sentry.io/\"\nmin_level = \"warning\"",
            "token",
        );
        assert_eq!(base_url_setting(&cfg).unwrap(), "https://de.sentry.io");
        assert_eq!(min_level_setting(&cfg).unwrap(), MinLevel::Warning);
    }

    #[tokio::test]
    async fn list_scopes_sorts_by_name_with_slug_ids() {
        let server = MockServer::start().await;
        mount_projects(&server, 1).await;
        let c = connect(&server, "");
        let scopes = c.list_scopes("projects").await.unwrap();
        let got: Vec<(&str, &str)> = scopes
            .iter()
            .map(|s| (s.id.as_str(), s.name.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("project-two", "alpha"),
                ("project-three", "Mike"),
                ("project-one", "Zulu")
            ]
        );
        assert!(matches!(
            c.list_scopes("environments").await,
            Err(ProviderError::Config(_))
        ));
    }

    #[tokio::test]
    async fn identify_and_server_time_pass_through() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/0/"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Date", "Thu, 03 Dec 2026 10:00:05 GMT")
                    .set_body_json(json!({
                        "user": {"id": "7", "name": "Ada Lovelace", "email": "ada@example.com", "username": "ada"}
                    })),
            )
            .mount(&server)
            .await;
        Mock::given(path("/api/0/organizations/contoso/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"slug": "contoso"})))
            .mount(&server)
            .await;
        let c = connect(&server, "");
        assert_eq!(
            c.server_time().await.unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 3, 10, 0, 5).unwrap()
        );
        assert_eq!(
            c.identify().await.unwrap(),
            Identity {
                id: "7".into(),
                display_name: "Ada Lovelace".into(),
                unique_name: "ada@example.com".into(),
                group_ids: Vec::new(),
            }
        );
    }

    #[tokio::test]
    async fn resolves_slugs_to_ids_skipping_unknown() {
        let server = MockServer::start().await;
        mount_projects(&server, 1).await;
        let s = shared(
            &server,
            &["project-one", "missing", "project-three"],
            PROJECTS_TTL,
        );
        assert_eq!(
            s.resolve_project_ids().await.unwrap(),
            ResolvedProjects::Ids(vec!["11".into(), "13".into()])
        );
    }

    #[tokio::test]
    async fn resolution_reports_all_and_none_resolved() {
        let server = MockServer::start().await;
        mount_projects(&server, 1).await;
        let none = shared(&server, &["missing"], PROJECTS_TTL);
        assert_eq!(
            none.resolve_project_ids().await.unwrap(),
            ResolvedProjects::NoneResolved
        );
        let all_server = MockServer::start().await;
        mount_projects(&all_server, 0).await;
        let all = shared(&all_server, &[], PROJECTS_TTL);
        assert_eq!(
            all.resolve_project_ids().await.unwrap(),
            ResolvedProjects::All
        );
    }

    #[tokio::test]
    async fn project_list_is_cached_until_the_ttl_expires() {
        let server = MockServer::start().await;
        mount_projects(&server, 1).await;
        let s = shared(&server, &["project-one"], PROJECTS_TTL);
        s.resolve_project_ids().await.unwrap();
        s.resolve_project_ids().await.unwrap();
        server.verify().await;

        let expired_server = MockServer::start().await;
        mount_projects(&expired_server, 2).await;
        let s = shared(&expired_server, &["project-one"], Duration::ZERO);
        s.resolve_project_ids().await.unwrap();
        s.resolve_project_ids().await.unwrap();
        expired_server.verify().await;
    }
}
