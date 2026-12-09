//! Read-only, unauthenticated HTTP client for the public Statuspage JSON API.

use std::time::Duration;

use chrono::{DateTime, Utc};
use herald_core::provider::ProviderError;
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, DATE, HeaderMap, LOCATION, RETRY_AFTER};
use serde::Deserialize;
use serde::de::DeserializeOwned;

const EXCERPT_CHARS: usize = 300;
const DEFAULT_RETRY_AFTER_SECS: u64 = 60;
const MAX_RETRY_AFTER_SECS: u64 = 300;

#[derive(Debug, thiserror::Error)]
pub enum StatusPageError {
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
}

impl From<StatusPageError> for ProviderError {
    fn from(e: StatusPageError) -> Self {
        match e {
            StatusPageError::Forbidden(m) => ProviderError::Forbidden(m),
            StatusPageError::NotFound(m) => ProviderError::NotFound(m),
            StatusPageError::Throttled { retry_after } => ProviderError::Throttled { retry_after },
            StatusPageError::Transport(m) => ProviderError::Transient(m),
            StatusPageError::Http { status, .. } if status >= 500 => ProviderError::Transient(
                format!("the status page returned http {status}; try again shortly"),
            ),
            StatusPageError::Http { .. }
            | StatusPageError::Client(_)
            | StatusPageError::Redirect(_)
            | StatusPageError::Decode { .. } => ProviderError::Other(e.to_string()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Page {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct AffectedComponent {
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct IncidentUpdate {
    pub id: String,
    pub status: String,
    pub body: String,
    pub created_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Incident {
    pub id: String,
    pub name: String,
    pub status: String,
    pub impact: String,
    pub shortlink: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub incident_updates: Vec<IncidentUpdate>,
    pub components: Vec<AffectedComponent>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Component {
    pub id: String,
    pub name: String,
    pub status: String,
    /// True for a group heading rather than a component.
    pub group: bool,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
pub struct IncidentsResponse {
    pub page: Page,
    pub incidents: Vec<Incident>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
pub struct ComponentsResponse {
    pub page: Page,
    pub components: Vec<Component>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct StatusResponse {
    page: Page,
}

pub struct StatusPageClient {
    base: String,
    http: reqwest::Client,
}

impl StatusPageClient {
    pub fn new(base_url: &str) -> Result<Self, StatusPageError> {
        let http = reqwest::Client::builder()
            .gzip(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .user_agent("herald")
            .build()
            .map_err(|e| StatusPageError::Client(e.to_string()))?;
        Ok(Self {
            base: base_url.trim_end_matches('/').to_string(),
            http,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base
    }

    /// The server clock from the `Date` header.
    pub async fn server_time(&self) -> Result<DateTime<Utc>, StatusPageError> {
        const PATH: &str = "api/v2/status.json";
        let (headers, _) = self.get_raw(PATH).await?;
        headers
            .get(DATE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| DateTime::parse_from_rfc2822(s).ok())
            .map(|d| d.with_timezone(&Utc))
            .ok_or_else(|| StatusPageError::Decode {
                path: PATH.to_string(),
                detail: "missing Date header".to_string(),
            })
    }

    /// The page name, which also proves the host serves the Statuspage API.
    pub async fn page_name(&self) -> Result<String, StatusPageError> {
        let r: StatusResponse = self.get_json("api/v2/status.json").await?;
        Ok(r.page.name)
    }

    pub async fn unresolved_incidents(&self) -> Result<IncidentsResponse, StatusPageError> {
        self.get_json("api/v2/incidents/unresolved.json").await
    }

    pub async fn recent_incidents(&self) -> Result<IncidentsResponse, StatusPageError> {
        self.get_json("api/v2/incidents.json").await
    }

    pub async fn components(&self) -> Result<ComponentsResponse, StatusPageError> {
        self.get_json("api/v2/components.json").await
    }

    async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, StatusPageError> {
        let (_, body) = self.get_raw(path).await?;
        let mut de = serde_json::Deserializer::from_slice(&body);
        serde_path_to_error::deserialize(&mut de).map_err(|e| StatusPageError::Decode {
            path: path.to_string(),
            detail: format!("{} (at {})", e.inner(), e.path()),
        })
    }

    async fn get_raw(&self, path: &str) -> Result<(HeaderMap, Vec<u8>), StatusPageError> {
        let url = format!("{}/{}", self.base, path.trim_start_matches('/'));
        let resp = self
            .http
            .get(&url)
            .header(ACCEPT, "application/json")
            .send()
            .await
            .map_err(transport_error)?;
        let status = resp.status();
        let headers = resp.headers().clone();
        if status.is_redirection() {
            return Err(StatusPageError::Redirect(redirect_host(&headers)));
        }
        let body = resp.bytes().await.map_err(transport_error)?.to_vec();
        if status.is_success() {
            return Ok((headers, body));
        }
        Err(match status {
            StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => {
                StatusPageError::Forbidden(excerpt(&body))
            }
            StatusCode::NOT_FOUND => StatusPageError::NotFound(path.to_string()),
            StatusCode::TOO_MANY_REQUESTS => StatusPageError::Throttled {
                retry_after: retry_after(&headers),
            },
            _ => StatusPageError::Http {
                status: status.as_u16(),
                body_excerpt: excerpt(&body),
            },
        })
    }
}

/// `Retry-After` seconds, else 60 s, clamped.
fn retry_after(headers: &HeaderMap) -> Duration {
    let secs = headers
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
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

fn transport_error(e: reqwest::Error) -> StatusPageError {
    let e = e.without_url();
    let mut msg = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        msg.push_str(": ");
        msg.push_str(&s.to_string());
        source = s.source();
    }
    StatusPageError::Transport(msg)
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
    use pretty_assertions::assert_eq;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn server_time_reads_date() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v2/status.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Date", "Thu, 03 Dec 2026 10:00:05 GMT")
                    .set_body_json(json!({"page": {"name": "Example"}})),
            )
            .mount(&server)
            .await;
        let c = StatusPageClient::new(&format!("{}/", server.uri())).unwrap();
        assert_eq!(
            c.server_time().await.unwrap().to_rfc3339(),
            "2026-12-03T10:00:05+00:00"
        );
        assert_eq!(c.page_name().await.unwrap(), "Example");
    }

    #[tokio::test]
    async fn maps_errors() {
        let server = MockServer::start().await;
        Mock::given(path("/api/v2/components.json"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "7"))
            .mount(&server)
            .await;
        Mock::given(path("/api/v2/incidents.json"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        Mock::given(path("/api/v2/incidents/unresolved.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
            .mount(&server)
            .await;
        let c = StatusPageClient::new(&server.uri()).unwrap();
        assert!(matches!(
            c.components().await,
            Err(StatusPageError::Throttled { retry_after }) if retry_after == Duration::from_secs(7)
        ));
        let e: ProviderError = c.recent_incidents().await.unwrap_err().into();
        assert!(matches!(e, ProviderError::Transient(_)));
        let e: ProviderError = c.unresolved_incidents().await.unwrap_err().into();
        assert!(matches!(e, ProviderError::Other(_)));
        let e: ProviderError = c.page_name().await.unwrap_err().into();
        assert!(matches!(e, ProviderError::NotFound(_)));
    }
}
