//! Read-only HTTP client for Sentry: bearer auth, paging and error mapping.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use herald_core::provider::{Identity, ProviderError};
use herald_core::secrets::{SecretError, SecretStore};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, AUTHORIZATION, DATE, HeaderMap, HeaderValue, LOCATION, RETRY_AFTER};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Deserializer};

/// Most pages one listing follows; a warning is logged and `capped` reported when hit.
pub const MAX_PAGES: usize = 10;
const PAGE_LIMIT: &str = "100";
const EXCERPT_CHARS: usize = 300;
const DEFAULT_RETRY_AFTER_SECS: u64 = 60;
const MAX_RETRY_AFTER_SECS: u64 = 300;
const RATE_LIMIT_RESET: &str = "x-sentry-rate-limit-reset";
const TIME_FORMAT: &str = "%Y-%m-%dT%H:%M:%S";

/// RFC 3986 unreserved characters stay as they are.
const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'.')
    .remove(b'-')
    .remove(b'_')
    .remove(b'~');

fn encode_segment(s: &str) -> String {
    utf8_percent_encode(s, PATH_SEGMENT).to_string()
}

#[derive(Debug, thiserror::Error)]
pub enum SentryError {
    #[error("unauthorized")]
    Unauthorized,
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("throttled, retry after {retry_after:?}")]
    Throttled { retry_after: Duration },
    #[error("transport error: {0}")]
    Transport(String),
    #[error("http {status}: {body_excerpt}")]
    Http { status: u16, body_excerpt: String },
    #[error("could not build http client: {0}")]
    Client(String),
    #[error("unexpected redirect to {0}")]
    Redirect(String),
    #[error("could not decode response from {path}: {detail}")]
    Decode { path: String, detail: String },
    #[error(transparent)]
    Auth(ProviderError),
}

impl From<SentryError> for ProviderError {
    fn from(e: SentryError) -> Self {
        match e {
            SentryError::Unauthorized => ProviderError::Unauthorized,
            SentryError::Forbidden(m) => ProviderError::Forbidden(m),
            SentryError::NotFound(m) => ProviderError::NotFound(m),
            SentryError::Throttled { retry_after } => ProviderError::Throttled { retry_after },
            SentryError::Transport(m) => ProviderError::Transient(m),
            SentryError::Http { status, .. } if status >= 500 => ProviderError::Transient(format!(
                "Sentry returned http {status}; try again shortly"
            )),
            SentryError::Http { .. }
            | SentryError::Client(_)
            | SentryError::Redirect(_)
            | SentryError::Decode { .. } => ProviderError::Other(e.to_string()),
            SentryError::Auth(p) => p,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Project {
    pub id: String,
    pub slug: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub id: String,
    #[serde(default)]
    pub short_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub culprit: Option<String>,
    #[serde(default)]
    pub permalink: String,
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub substatus: Option<String>,
    #[serde(default)]
    pub first_seen: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_seen: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "number_or_string")]
    pub count: Option<u64>,
    #[serde(default, deserialize_with = "number_or_string")]
    pub user_count: Option<u64>,
    pub project: Project,
}

/// Sentry sends `count` as a string and `userCount` as a number.
fn number_or_string<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Num(u64),
        Text(String),
    }
    Ok(match Option::<Raw>::deserialize(d)? {
        Some(Raw::Num(n)) => Some(n),
        Some(Raw::Text(s)) => s.trim().parse().ok(),
        None => None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueSort {
    New,
    Date,
}

impl IssueSort {
    fn as_str(self) -> &'static str {
        match self {
            IssueSort::New => "new",
            IssueSort::Date => "date",
        }
    }
}

/// Time bound of an issues listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueWindow {
    Range {
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    },
    /// A relative period such as `14d`.
    StatsPeriod(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueQuery {
    pub query: String,
    /// Numeric project ids; empty means every project the token can see (`-1`).
    pub project_ids: Vec<String>,
    pub environments: Vec<String>,
    pub window: IssueWindow,
    pub sort: IssueSort,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuesPage {
    pub issues: Vec<Issue>,
    /// The page cap was reached with more results left.
    pub capped: bool,
}

pub struct SentryClient {
    base: String,
    organization: String,
    connection_id: String,
    secrets: Arc<dyn SecretStore>,
    http: reqwest::Client,
}

impl SentryClient {
    pub fn new(
        base_url: &str,
        organization: &str,
        connection_id: &str,
        secrets: Arc<dyn SecretStore>,
    ) -> Result<SentryClient, SentryError> {
        let http = reqwest::Client::builder()
            .gzip(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .user_agent("herald")
            .build()
            .map_err(|e| SentryError::Client(e.to_string()))?;
        Ok(SentryClient {
            base: base_url.trim_end_matches('/').to_string(),
            organization: organization.to_string(),
            connection_id: connection_id.to_string(),
            secrets,
            http,
        })
    }

    pub fn organization(&self) -> &str {
        &self.organization
    }

    pub async fn server_time(&self) -> Result<DateTime<Utc>, SentryError> {
        let (headers, _) = self.get_raw("api/0/", &[]).await?;
        headers
            .get(DATE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| DateTime::parse_from_rfc2822(s).ok())
            .map(|d| d.with_timezone(&Utc))
            .ok_or_else(|| SentryError::Decode {
                path: "api/0/".to_string(),
                detail: "missing Date header".to_string(),
            })
    }

    pub async fn identify(&self) -> Result<Identity, SentryError> {
        let root: Root = self.get_json("api/0/", &[]).await?;
        let user = root.user.ok_or_else(|| {
            SentryError::Auth(ProviderError::Config(
                "use a user auth token; organization tokens are not supported".to_string(),
            ))
        })?;
        match self.get_json::<IgnoredAny>(&self.org_path(""), &[]).await {
            Ok(_) => {}
            Err(SentryError::NotFound(_)) => {
                return Err(SentryError::Auth(ProviderError::Config(format!(
                    "organization {} not found at {}",
                    self.organization, self.base
                ))));
            }
            Err(e) => return Err(e),
        }
        let non_empty = |s: &Option<String>| s.clone().filter(|s| !s.is_empty());
        let display_name = non_empty(&user.name)
            .or_else(|| non_empty(&user.username))
            .unwrap_or_default();
        let unique_name = non_empty(&user.email)
            .or_else(|| non_empty(&user.username))
            .unwrap_or_default();
        Ok(Identity {
            id: user.id,
            display_name,
            unique_name,
            group_ids: Vec::new(),
        })
    }

    pub async fn projects(&self) -> Result<Vec<Project>, SentryError> {
        let (projects, capped) = self
            .get_pages(
                &self.org_path("projects/"),
                Vec::new(),
                |_: &[Project]| false,
            )
            .await?;
        if capped {
            tracing::warn!(
                organization = %self.organization,
                "project listing was capped; projects past the cap are ignored"
            );
        }
        Ok(projects)
    }

    /// Fetches issue pages until the results run out, the cap is hit, or `stop` returns true
    /// for a page (that page is still included).
    pub async fn issues(
        &self,
        q: &IssueQuery,
        stop: impl FnMut(&[Issue]) -> bool,
    ) -> Result<IssuesPage, SentryError> {
        let mut params: Vec<(String, String)> = vec![("query".into(), q.query.clone())];
        if q.project_ids.is_empty() {
            params.push(("project".into(), "-1".into()));
        } else {
            params.extend(q.project_ids.iter().map(|p| ("project".into(), p.clone())));
        }
        params.extend(
            q.environments
                .iter()
                .map(|e| ("environment".to_string(), e.clone())),
        );
        match &q.window {
            IssueWindow::Range { start, end } => {
                params.push(("start".into(), start.format(TIME_FORMAT).to_string()));
                params.push(("end".into(), end.format(TIME_FORMAT).to_string()));
            }
            IssueWindow::StatsPeriod(p) => params.push(("statsPeriod".into(), p.clone())),
        }
        params.push(("sort".into(), q.sort.as_str().into()));
        params.push(("limit".into(), PAGE_LIMIT.into()));
        params.push(("groupStatsPeriod".into(), String::new()));
        let (issues, capped) = self
            .get_pages(&self.org_path("issues/"), params, stop)
            .await?;
        Ok(IssuesPage { issues, capped })
    }

    fn org_path(&self, rest: &str) -> String {
        format!(
            "api/0/organizations/{}/{rest}",
            encode_segment(&self.organization)
        )
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        params: &[(String, String)],
    ) -> Result<T, SentryError> {
        let (_, body) = self.get_raw(path, params).await?;
        decode(&body, path)
    }

    async fn get_pages<T: DeserializeOwned>(
        &self,
        path: &str,
        params: Vec<(String, String)>,
        mut stop: impl FnMut(&[T]) -> bool,
    ) -> Result<(Vec<T>, bool), SentryError> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut p = params.clone();
            if let Some(c) = &cursor {
                p.push(("cursor".into(), c.clone()));
            }
            let (headers, body) = self.get_raw(path, &p).await?;
            let page: Vec<T> = decode(&body, path)?;
            let done = stop(&page);
            all.extend(page);
            cursor = next_cursor(&headers);
            if done || cursor.is_none() {
                return Ok((all, false));
            }
        }
        tracing::warn!(path, pages = MAX_PAGES, "sentry listing hit the page cap");
        Ok((all, true))
    }

    fn token(&self) -> Result<String, ProviderError> {
        self.secrets
            .get(&self.connection_id)
            .map_err(|e| {
                let kind = match e {
                    SecretError::Backend(_) => "Backend",
                    SecretError::NoNativeStore => "NoNativeStore",
                };
                ProviderError::Other(format!("secret store error: {kind}"))
            })?
            .filter(|t| !t.is_empty())
            .ok_or(ProviderError::MissingCredentials)
    }

    async fn get_raw(
        &self,
        path: &str,
        params: &[(String, String)],
    ) -> Result<(HeaderMap, Vec<u8>), SentryError> {
        let url = format!("{}/{}", self.base, path.trim_start_matches('/'));
        let token = self.token().map_err(SentryError::Auth)?;
        let mut auth = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| SentryError::Auth(ProviderError::Other("invalid authorization".into())))?;
        auth.set_sensitive(true);
        let mut req = self
            .http
            .get(&url)
            .header(AUTHORIZATION, auth)
            .header(ACCEPT, "application/json");
        if !params.is_empty() {
            req = req.query(params);
        }
        let resp = req.send().await.map_err(transport_error)?;
        let status = resp.status();
        let headers = resp.headers().clone();
        if status.is_redirection() {
            return Err(SentryError::Redirect(redirect_host(&headers)));
        }
        let body = resp.bytes().await.map_err(transport_error)?.to_vec();
        if status.is_success() {
            return Ok((headers, body));
        }
        Err(match status {
            StatusCode::UNAUTHORIZED => SentryError::Unauthorized,
            StatusCode::FORBIDDEN => SentryError::Forbidden(excerpt(&body)),
            StatusCode::NOT_FOUND => SentryError::NotFound(path.to_string()),
            StatusCode::TOO_MANY_REQUESTS => SentryError::Throttled {
                retry_after: retry_after(&headers, Utc::now()),
            },
            _ => SentryError::Http {
                status: status.as_u16(),
                body_excerpt: excerpt(&body),
            },
        })
    }
}

#[derive(Deserialize)]
struct Root {
    user: Option<RootUser>,
}

#[derive(Deserialize)]
struct RootUser {
    id: String,
    name: Option<String>,
    email: Option<String>,
    username: Option<String>,
}

/// The `cursor` of the `rel="next"` link, when it still has results.
fn next_cursor(headers: &HeaderMap) -> Option<String> {
    let link = headers.get("link")?.to_str().ok()?;
    for entry in link.split('<').skip(1) {
        let Some((_, params)) = entry.split_once('>') else {
            continue;
        };
        let mut rel = None;
        let mut results = None;
        let mut cursor = None;
        for part in params.split(';') {
            let Some((k, v)) = part.split_once('=') else {
                continue;
            };
            let v = v.trim().trim_end_matches(',').trim().trim_matches('"');
            match k.trim() {
                "rel" => rel = Some(v),
                "results" => results = Some(v),
                "cursor" => cursor = Some(v),
                _ => {}
            }
        }
        if rel == Some("next") && results == Some("true") {
            return cursor.filter(|c| !c.is_empty()).map(str::to_string);
        }
    }
    None
}

/// `Retry-After` seconds, else the `X-Sentry-Rate-Limit-Reset` epoch minus now, else 60 s.
fn retry_after(headers: &HeaderMap, now: DateTime<Utc>) -> Duration {
    let header_u64 = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
    };
    let secs = header_u64(RETRY_AFTER.as_str())
        .or_else(|| {
            header_u64(RATE_LIMIT_RESET).map(|reset| {
                i64::try_from(reset)
                    .unwrap_or(i64::MAX)
                    .saturating_sub(now.timestamp())
                    .max(0) as u64
            })
        })
        .unwrap_or(DEFAULT_RETRY_AFTER_SECS);
    Duration::from_secs(secs.clamp(1, MAX_RETRY_AFTER_SECS))
}

fn redirect_host(headers: &HeaderMap) -> String {
    headers
        .get(LOCATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|l| url::Url::parse(l).ok())
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| "an unknown location".to_string())
}

fn transport_error(e: reqwest::Error) -> SentryError {
    let e = e.without_url();
    let mut msg = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        msg.push_str(": ");
        msg.push_str(&s.to_string());
        source = s.source();
    }
    SentryError::Transport(msg)
}

fn decode<T: DeserializeOwned>(body: &[u8], path: &str) -> Result<T, SentryError> {
    let mut de = serde_json::Deserializer::from_slice(body);
    serde_path_to_error::deserialize(&mut de).map_err(|e| SentryError::Decode {
        path: path.to_string(),
        detail: format!("{} (at {})", e.inner(), e.path()),
    })
}

fn excerpt(body: &[u8]) -> String {
    String::from_utf8_lossy(body)
        .chars()
        .take(EXCERPT_CHARS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use herald_core::secrets::MemorySecretStore;
    use pretty_assertions::assert_eq;
    use serde_json::{Value, json};
    use wiremock::matchers::{header, method, path, query_param, query_param_is_missing};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    const TOKEN: &str = "sntrys_test_token";
    const ISSUES: &str = "/api/0/organizations/contoso/issues/";
    const PROJECTS: &str = "/api/0/organizations/contoso/projects/";

    fn client_with(server: &MockServer, secrets: MemorySecretStore) -> SentryClient {
        SentryClient::new(
            &format!("{}/", server.uri()),
            "contoso",
            "conn",
            Arc::new(secrets),
        )
        .unwrap()
    }

    fn client(server: &MockServer) -> SentryClient {
        let secrets = MemorySecretStore::new();
        secrets.set("conn", TOKEN).unwrap();
        client_with(server, secrets)
    }

    fn at(h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 3, h, m, 5).unwrap()
    }

    fn issue_json(id: &str) -> Value {
        json!({
            "id": id,
            "shortId": format!("PROJECT-ONE-{id}"),
            "title": "TypeError: boom",
            "culprit": "app.main",
            "permalink": format!("https://sentry.example.com/organizations/contoso/issues/{id}/"),
            "level": "error",
            "priority": "high",
            "status": "unresolved",
            "substatus": "new",
            "firstSeen": "2026-12-03T09:00:00.000000Z",
            "lastSeen": "2026-12-03T09:30:00Z",
            "count": "42",
            "userCount": 3,
            "project": {"id": "11", "slug": "project-one", "name": "Project One"},
            "stats": {"unused": []}
        })
    }

    fn query() -> IssueQuery {
        IssueQuery {
            query: "is:unresolved".into(),
            project_ids: Vec::new(),
            environments: Vec::new(),
            window: IssueWindow::StatsPeriod("14d".into()),
            sort: IssueSort::Date,
        }
    }

    fn next_link(cursor: &str) -> String {
        format!(
            "<https://sentry.example.com/x/?cursor=0:0:1>; rel=\"previous\"; results=\"false\"; cursor=\"0:0:1\", \
             <https://sentry.example.com/x/?cursor={cursor}>; rel=\"next\"; results=\"true\"; cursor=\"{cursor}\""
        )
    }

    const LAST_LINK: &str = "<https://sentry.example.com/x/>; rel=\"previous\"; results=\"true\"; cursor=\"0:0:1\", \
         <https://sentry.example.com/x/>; rel=\"next\"; results=\"false\"; cursor=\"0:200:0\"";

    async fn projects_err(r: ResponseTemplate) -> ProviderError {
        let server = MockServer::start().await;
        Mock::given(path(PROJECTS))
            .respond_with(r)
            .mount(&server)
            .await;
        client(&server).projects().await.unwrap_err().into()
    }

    fn values(r: &Request, key: &str) -> Vec<String> {
        r.url
            .query_pairs()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
            .collect()
    }

    async fn mount_issues(server: &MockServer, r: ResponseTemplate) {
        Mock::given(path(ISSUES))
            .respond_with(r)
            .mount(server)
            .await;
    }

    async fn only_request(server: &MockServer) -> Request {
        let mut reqs = server.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 1);
        reqs.remove(0)
    }

    #[tokio::test]
    async fn server_time_reads_date_and_sends_bearer() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/0/"))
            .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Date", "Thu, 03 Dec 2026 10:00:05 GMT")
                    .set_body_json(json!({})),
            )
            .expect(1)
            .mount(&server)
            .await;
        assert_eq!(client(&server).server_time().await.unwrap(), at(10, 0));
    }

    #[tokio::test]
    async fn identify_maps_user_and_checks_org() {
        let server = MockServer::start().await;
        Mock::given(path("/api/0/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "version": "0",
                "user": {"id": "7", "name": "Ada Lovelace", "email": "ada@example.com", "username": "ada"}
            })))
            .mount(&server)
            .await;
        Mock::given(path("/api/0/organizations/contoso/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"slug": "contoso"})))
            .expect(1)
            .mount(&server)
            .await;
        let id = client(&server).identify().await.unwrap();
        assert_eq!(
            id,
            Identity {
                id: "7".into(),
                display_name: "Ada Lovelace".into(),
                unique_name: "ada@example.com".into(),
                group_ids: Vec::new(),
            }
        );
    }

    #[tokio::test]
    async fn identify_falls_back_to_username() {
        let server = MockServer::start().await;
        Mock::given(path("/api/0/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"user": {"id": "7", "name": "", "email": null, "username": "ada"}}),
            ))
            .mount(&server)
            .await;
        Mock::given(path("/api/0/organizations/contoso/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&server)
            .await;
        let id = client(&server).identify().await.unwrap();
        assert_eq!(
            (id.display_name.as_str(), id.unique_name.as_str()),
            ("ada", "ada")
        );
    }

    #[tokio::test]
    async fn identify_rejects_organization_token() {
        let server = MockServer::start().await;
        Mock::given(path("/api/0/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"user": null})))
            .mount(&server)
            .await;
        let e: ProviderError = client(&server).identify().await.unwrap_err().into();
        assert_eq!(
            e,
            ProviderError::Config(
                "use a user auth token; organization tokens are not supported".into()
            )
        );
    }

    #[tokio::test]
    async fn identify_maps_org_404_to_config() {
        let server = MockServer::start().await;
        Mock::given(path("/api/0/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"user": {"id": "7"}})))
            .mount(&server)
            .await;
        Mock::given(path("/api/0/organizations/contoso/"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let e: ProviderError = client(&server).identify().await.unwrap_err().into();
        assert_eq!(
            e,
            ProviderError::Config(format!(
                "organization contoso not found at {}",
                server.uri()
            ))
        );
    }

    #[tokio::test]
    async fn projects_follow_link_cursor() {
        let server = MockServer::start().await;
        Mock::given(path(PROJECTS))
            .and(query_param_is_missing("cursor"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Link", next_link("0:100:0").as_str())
                    .set_body_json(json!([{"id": "1", "slug": "project-one", "name": "One"}])),
            )
            .mount(&server)
            .await;
        Mock::given(path(PROJECTS))
            .and(query_param("cursor", "0:100:0"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Link", LAST_LINK)
                    .set_body_json(json!([{"id": "2", "slug": "project-two", "name": "Two"}])),
            )
            .mount(&server)
            .await;
        let got = client(&server).projects().await.unwrap();
        assert_eq!(
            got.iter().map(|p| p.slug.as_str()).collect::<Vec<_>>(),
            ["project-one", "project-two"]
        );
    }

    #[tokio::test]
    async fn issues_send_range_params_and_repeat_projects_and_environments() {
        let server = MockServer::start().await;
        mount_issues(
            &server,
            ResponseTemplate::new(200).set_body_json(json!([issue_json("1")])),
        )
        .await;
        let q = IssueQuery {
            query: "is:unresolved level:[error,fatal]".into(),
            project_ids: vec!["11".into(), "12".into()],
            environments: vec!["production".into(), "staging".into()],
            window: IssueWindow::Range {
                start: at(9, 0),
                end: at(10, 0),
            },
            sort: IssueSort::New,
        };
        let page = client(&server).issues(&q, |_| false).await.unwrap();
        assert_eq!(page.issues.len(), 1);
        assert!(!page.capped);
        let r = only_request(&server).await;
        assert_eq!(values(&r, "query"), ["is:unresolved level:[error,fatal]"]);
        assert_eq!(values(&r, "project"), ["11", "12"]);
        assert_eq!(values(&r, "environment"), ["production", "staging"]);
        assert_eq!(values(&r, "start"), ["2026-12-03T09:00:05"]);
        assert_eq!(values(&r, "end"), ["2026-12-03T10:00:05"]);
        assert!(values(&r, "statsPeriod").is_empty());
        assert_eq!(values(&r, "sort"), ["new"]);
        assert_eq!(values(&r, "limit"), ["100"]);
        assert_eq!(values(&r, "groupStatsPeriod"), [""]);
        assert!(values(&r, "cursor").is_empty());
    }

    #[tokio::test]
    async fn issues_default_to_all_projects_and_stats_period() {
        let server = MockServer::start().await;
        mount_issues(&server, ResponseTemplate::new(200).set_body_json(json!([]))).await;
        client(&server).issues(&query(), |_| false).await.unwrap();
        let r = only_request(&server).await;
        assert_eq!(values(&r, "project"), ["-1"]);
        assert_eq!(values(&r, "statsPeriod"), ["14d"]);
        assert_eq!(values(&r, "sort"), ["date"]);
        assert!(values(&r, "start").is_empty());
        assert!(values(&r, "environment").is_empty());
    }

    #[tokio::test]
    async fn issues_follow_next_link_and_stop_on_results_false() {
        let server = MockServer::start().await;
        Mock::given(path(ISSUES))
            .and(query_param_is_missing("cursor"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Link", next_link("0:100:0").as_str())
                    .set_body_json(json!([issue_json("1")])),
            )
            .mount(&server)
            .await;
        Mock::given(path(ISSUES))
            .and(query_param("cursor", "0:100:0"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Link", LAST_LINK)
                    .set_body_json(json!([issue_json("2")])),
            )
            .expect(1)
            .mount(&server)
            .await;
        let page = client(&server).issues(&query(), |_| false).await.unwrap();
        assert_eq!(
            page.issues
                .iter()
                .map(|i| i.id.as_str())
                .collect::<Vec<_>>(),
            ["1", "2"]
        );
        assert!(!page.capped);
    }

    #[tokio::test]
    async fn issues_report_the_page_cap() {
        let server = MockServer::start().await;
        mount_issues(
            &server,
            ResponseTemplate::new(200)
                .insert_header("Link", next_link("0:100:0").as_str())
                .set_body_json(json!([issue_json("1")])),
        )
        .await;
        let page = client(&server).issues(&query(), |_| false).await.unwrap();
        assert!(page.capped);
        assert_eq!(page.issues.len(), MAX_PAGES);
        assert_eq!(server.received_requests().await.unwrap().len(), MAX_PAGES);
    }

    #[tokio::test]
    async fn issues_stop_early_when_the_predicate_says_so() {
        let server = MockServer::start().await;
        mount_issues(
            &server,
            ResponseTemplate::new(200)
                .insert_header("Link", next_link("0:100:0").as_str())
                .set_body_json(json!([issue_json("1")])),
        )
        .await;
        let page = client(&server)
            .issues(&query(), |p| p.iter().any(|i| i.id == "1"))
            .await
            .unwrap();
        assert_eq!(page.issues.len(), 1);
        assert!(!page.capped);
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn issue_dto_reads_string_and_number_counts_and_tolerates_gaps() {
        let server = MockServer::start().await;
        let a = issue_json("1");
        let mut b = issue_json("2");
        b["count"] = json!(7);
        let mut c = issue_json("3");
        let o = c.as_object_mut().unwrap();
        for k in ["firstSeen", "count", "userCount", "culprit", "priority"] {
            o.remove(k);
        }
        mount_issues(
            &server,
            ResponseTemplate::new(200).set_body_json(json!([a, b, c])),
        )
        .await;
        let page = client(&server).issues(&query(), |_| false).await.unwrap();
        let [a, b, c] = &page.issues[..] else {
            panic!("expected three issues");
        };
        assert_eq!((a.count, a.user_count), (Some(42), Some(3)));
        assert_eq!(b.count, Some(7));
        assert_eq!(a.priority.as_deref(), Some("high"));
        assert_eq!(c.priority, None);
        assert_eq!(a.first_seen, Some(at(9, 0) - chrono::Duration::seconds(5)));
        assert_eq!(
            (c.first_seen, c.count, c.user_count, c.culprit.as_deref()),
            (None, None, None, None)
        );
        assert_eq!(c.project.slug, "project-one");
    }

    #[tokio::test]
    async fn decode_error_names_the_path_not_the_body() {
        let server = MockServer::start().await;
        mount_issues(
            &server,
            ResponseTemplate::new(200).set_body_json(
                json!([{"id": "1", "project": {"id": {"secret": "hunter2"}, "slug": "s"}}]),
            ),
        )
        .await;
        let e: ProviderError = client(&server)
            .issues(&query(), |_| false)
            .await
            .unwrap_err()
            .into();
        let ProviderError::Other(m) = e else {
            panic!("expected Other");
        };
        assert!(m.contains("[0].project.id"), "{m}");
        assert!(!m.contains("hunter2"), "{m}");
    }

    #[tokio::test]
    async fn status_codes_map_to_provider_errors() {
        assert_eq!(
            projects_err(ResponseTemplate::new(401)).await,
            ProviderError::Unauthorized
        );
        assert!(matches!(
            projects_err(ResponseTemplate::new(403).set_body_string("no")).await,
            ProviderError::Forbidden(m) if m == "no"
        ));
        assert!(matches!(
            projects_err(ResponseTemplate::new(404)).await,
            ProviderError::NotFound(_)
        ));
        assert!(matches!(
            projects_err(ResponseTemplate::new(503)).await,
            ProviderError::Transient(_)
        ));
        assert!(matches!(
            projects_err(ResponseTemplate::new(400)).await,
            ProviderError::Other(_)
        ));
    }

    #[tokio::test]
    async fn redirect_is_not_followed() {
        let e = projects_err(
            ResponseTemplate::new(302).insert_header("Location", "https://login.example.com/x"),
        )
        .await;
        assert_eq!(
            e,
            ProviderError::Other("unexpected redirect to login.example.com".into())
        );
    }

    #[tokio::test]
    async fn throttle_uses_retry_after_then_reset_then_default() {
        assert_eq!(
            projects_err(ResponseTemplate::new(429).insert_header("Retry-After", "17")).await,
            ProviderError::Throttled {
                retry_after: Duration::from_secs(17)
            }
        );
        let reset = (Utc::now().timestamp() + 30).to_string();
        let ProviderError::Throttled { retry_after } = projects_err(
            ResponseTemplate::new(429).insert_header(RATE_LIMIT_RESET, reset.as_str()),
        )
        .await
        else {
            panic!("expected Throttled");
        };
        assert!(
            (25..=30).contains(&retry_after.as_secs()),
            "{retry_after:?}"
        );
        assert_eq!(
            projects_err(ResponseTemplate::new(429)).await,
            ProviderError::Throttled {
                retry_after: Duration::from_secs(60)
            }
        );
    }

    #[test]
    fn retry_after_is_clamped() {
        let now = at(10, 0);
        let hdr = |name: &'static str, v: String| {
            let mut h = HeaderMap::new();
            h.insert(name, HeaderValue::from_str(&v).unwrap());
            h
        };
        assert_eq!(
            retry_after(&hdr("retry-after", "9999".into()), now),
            Duration::from_secs(300)
        );
        assert_eq!(
            retry_after(&hdr("retry-after", "0".into()), now),
            Duration::from_secs(1)
        );
        let past = (now.timestamp() - 100).to_string();
        assert_eq!(
            retry_after(&hdr(RATE_LIMIT_RESET, past), now),
            Duration::from_secs(1)
        );
    }

    #[tokio::test]
    async fn missing_secret_is_missing_credentials_and_sends_nothing() {
        let server = MockServer::start().await;
        let c = client_with(&server, MemorySecretStore::new());
        let e: ProviderError = c.projects().await.unwrap_err().into();
        assert_eq!(e, ProviderError::MissingCredentials);
        assert!(server.received_requests().await.unwrap().is_empty());
    }
}
