//! Read-only fetch of one JSON document: optional header auth, size cap, error mapping.

use std::sync::Arc;
use std::time::Duration;

use herald_core::provider::ProviderError;
use herald_core::secrets::{SecretError, SecretStore};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};
use serde_json::Value;

use crate::settings::{AuthKind, Settings};

/// Largest body read; anything bigger is refused.
pub const MAX_BODY_BYTES: usize = 1024 * 1024;
const DEFAULT_RETRY_AFTER_SECS: u64 = 60;
const MAX_RETRY_AFTER_SECS: u64 = 300;
const EXCERPT_CHARS: usize = 200;

pub struct WatchClient {
    url: String,
    auth: AuthKind,
    header_name: String,
    connection_id: String,
    secrets: Arc<dyn SecretStore>,
    http: reqwest::Client,
}

impl WatchClient {
    pub fn new(
        settings: &Settings,
        connection_id: &str,
        secrets: Arc<dyn SecretStore>,
    ) -> Result<WatchClient, ProviderError> {
        let http = reqwest::Client::builder()
            .gzip(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .user_agent("herald")
            .build()
            .map_err(|e| ProviderError::Other(format!("could not build http client: {e}")))?;
        Ok(WatchClient {
            url: settings.url.clone(),
            auth: settings.auth,
            header_name: settings.header_name.clone(),
            connection_id: connection_id.to_string(),
            secrets,
            http,
        })
    }

    fn secret(&self) -> Result<String, ProviderError> {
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

    /// GETs the document and parses it as JSON.
    pub async fn fetch(&self) -> Result<Value, ProviderError> {
        let mut req = self.http.get(&self.url).header(ACCEPT, "application/json");
        if self.auth == AuthKind::Header {
            let name = HeaderName::from_bytes(self.header_name.as_bytes())
                .map_err(|_| ProviderError::Config("invalid header_name".into()))?;
            let mut value = HeaderValue::from_str(&self.secret()?)
                .map_err(|_| ProviderError::Other("invalid header value".into()))?;
            value.set_sensitive(true);
            req = req.header(name, value);
        }
        let mut resp = req.send().await.map_err(transport_error)?;
        let status = resp.status();
        if status.is_redirection() {
            return Err(ProviderError::Other(
                "the URL redirects; use the final URL".into(),
            ));
        }
        let headers = resp.headers().clone();
        if resp
            .content_length()
            .is_some_and(|n| n > MAX_BODY_BYTES as u64)
        {
            return Err(too_large());
        }
        let mut body: Vec<u8> = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(transport_error)? {
            if body.len() + chunk.len() > MAX_BODY_BYTES {
                return Err(too_large());
            }
            body.extend_from_slice(&chunk);
        }
        if status.is_success() {
            return serde_json::from_slice(&body)
                .map_err(|_| ProviderError::Transient("response is not valid JSON".into()));
        }
        Err(match status {
            StatusCode::UNAUTHORIZED => ProviderError::Unauthorized,
            StatusCode::FORBIDDEN => ProviderError::Forbidden(excerpt(&body)),
            StatusCode::NOT_FOUND => ProviderError::NotFound(self.url.clone()),
            StatusCode::TOO_MANY_REQUESTS => ProviderError::Throttled {
                retry_after: retry_after(&headers),
            },
            s if s.is_server_error() => {
                ProviderError::Transient(format!("server returned http {}", s.as_u16()))
            }
            s => ProviderError::Other(format!("http {}: {}", s.as_u16(), excerpt(&body))),
        })
    }
}

fn too_large() -> ProviderError {
    ProviderError::Transient(format!(
        "response is larger than {} KiB",
        MAX_BODY_BYTES / 1024
    ))
}

fn retry_after(headers: &HeaderMap) -> Duration {
    let secs = headers
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_RETRY_AFTER_SECS);
    Duration::from_secs(secs.clamp(1, MAX_RETRY_AFTER_SECS))
}

fn transport_error(e: reqwest::Error) -> ProviderError {
    let e = e.without_url();
    let mut msg = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        msg.push_str(": ");
        msg.push_str(&s.to_string());
        source = s.source();
    }
    ProviderError::Transient(msg)
}

fn excerpt(body: &[u8]) -> String {
    String::from_utf8_lossy(body)
        .chars()
        .take(EXCERPT_CHARS)
        .collect()
}
