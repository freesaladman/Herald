//! Provider factory and connection for the JSON watch.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use futures_util::future::BoxFuture;
use herald_core::config::{ConfigError, ConnectionConfig};
use herald_core::event::event_types as ev;
use herald_core::provider::{
    AuthMethodSpec, Connection, FieldKind, FieldSpec, Identity, ProviderError, ProviderFactory,
    RemoteRepo, SecretSpec, Source, SourceInfo, Tier,
};
use herald_core::secrets::SecretStore;

use crate::client::WatchClient;
use crate::settings::{AuthKind, Settings};
use crate::watch::WatchSource;

const KIND: &str = "json";

pub struct JsonProviderFactory;

fn field(key: &str, label: &str, required: bool, placeholder: &str, help: &str) -> FieldSpec {
    FieldSpec {
        key: key.into(),
        label: label.into(),
        kind: FieldKind::Text,
        required,
        placeholder: Some(placeholder.into()).filter(|p: &String| !p.is_empty()),
        help: Some(help.into()).filter(|h: &String| !h.is_empty()),
        advanced: false,
    }
}

impl ProviderFactory for JsonProviderFactory {
    fn kind(&self) -> &'static str {
        KIND
    }

    fn secret_label(&self) -> &'static str {
        "Header value"
    }

    fn display_name(&self) -> &'static str {
        "JSON watch"
    }

    fn connection_fields(&self) -> Vec<FieldSpec> {
        let advanced = |mut f: FieldSpec| {
            f.advanced = true;
            f
        };
        vec![
            field(
                "url",
                "URL",
                true,
                "https://example.com/api/status",
                "The JSON document to poll with GET",
            ),
            field(
                "path",
                "Value path",
                true,
                "/status/indicator",
                "JSON pointer (RFC 6901) to the value to watch; array items are numbered, e.g. /items/0/state",
            ),
            field(
                "label",
                "Label",
                false,
                "",
                "Shown in notifications; defaults to the host",
            ),
            field(
                "mode",
                "Mode",
                false,
                "change",
                "change (any difference), threshold (needs op and value) or regex (needs value)",
            ),
            field(
                "op",
                "Operator",
                false,
                ">",
                "Threshold mode: >, >=, <, <=, == or !=",
            ),
            field(
                "value",
                "Value",
                false,
                "",
                "Threshold mode: the number to compare with. Regex mode: the pattern",
            ),
            advanced(field(
                "header_name",
                "Header name",
                false,
                "Authorization",
                "Header that carries the secret with header auth",
            )),
        ]
    }

    fn default_bots(&self) -> Vec<String> {
        Vec::new()
    }

    fn auth_methods(&self) -> Vec<AuthMethodSpec> {
        vec![
            AuthMethodSpec {
                id: "none".into(),
                label: "No authentication".into(),
                help: None,
                secret: None,
            },
            AuthMethodSpec {
                id: "header".into(),
                label: "Secret in a header".into(),
                help: Some(
                    "The value is stored in the OS keychain and sent with every poll".into(),
                ),
                secret: Some(SecretSpec {
                    label: "Header value".into(),
                    help: Some("Sent as is, e.g. Bearer abc123 for Authorization".into()),
                }),
            },
        ]
    }

    fn validate(&self, cfg: &ConnectionConfig) -> Vec<ConfigError> {
        match Settings::parse(cfg) {
            Ok(_) => Vec::new(),
            Err(errs) => errs
                .into_iter()
                .map(|(path, msg)| ConfigError::new(path, msg))
                .collect(),
        }
    }

    fn connect(
        &self,
        cfg: &ConnectionConfig,
        secrets: Arc<dyn SecretStore>,
    ) -> Result<Arc<dyn Connection>, ProviderError> {
        let settings = Settings::parse(cfg).map_err(|errs| {
            ProviderError::Config(
                errs.into_iter()
                    .map(|(_, m)| m)
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        })?;
        let client = Arc::new(WatchClient::new(&settings, &cfg.id, secrets)?);
        Ok(Arc::new(JsonConnection {
            id: cfg.id.clone(),
            settings: Arc::new(settings),
            client,
        }))
    }

    fn parse_remote(&self, _git_remote_url: &str) -> Option<RemoteRepo> {
        None
    }

    fn sources(&self) -> Vec<SourceInfo> {
        vec![SourceInfo {
            name: "watch",
            tier: Tier::Fast,
            event_types: vec![ev::WATCH_CHANGED, ev::WATCH_MATCHED],
        }]
    }
}

pub struct JsonConnection {
    id: String,
    settings: Arc<Settings>,
    client: Arc<WatchClient>,
}

impl Connection for JsonConnection {
    fn id(&self) -> &str {
        &self.id
    }

    fn provider(&self) -> &'static str {
        KIND
    }

    fn auth_method(&self) -> &str {
        match self.settings.auth {
            AuthKind::None => "none",
            AuthKind::Header => "header",
        }
    }

    /// Fetches the document and checks the path, so a wizard test catches a bad URL,
    /// credential or path.
    fn identify(&self) -> BoxFuture<'_, Result<Identity, ProviderError>> {
        Box::pin(async move {
            let doc = self.client.fetch().await?;
            if doc.pointer(&self.settings.path).is_none() {
                return Err(ProviderError::Config(format!(
                    "path {} not found in the response",
                    self.settings.path
                )));
            }
            Ok(Identity {
                id: self.settings.host.clone(),
                display_name: self.settings.label.clone(),
                unique_name: self.settings.host.clone(),
                group_ids: Vec::new(),
            })
        })
    }

    fn server_time(&self) -> BoxFuture<'_, Result<DateTime<Utc>, ProviderError>> {
        Box::pin(async { Ok(Utc::now()) })
    }

    fn sources(&self) -> Vec<Box<dyn Source>> {
        vec![Box::new(WatchSource::new(
            self.settings.clone(),
            self.client.clone(),
        ))]
    }

    fn credentials_changed(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use herald_core::config::Config;
    use herald_core::event::Event;
    use herald_core::provider::{PollOutcome, ProviderRegistry, SyncContext};
    use herald_core::secrets::MemorySecretStore;
    use herald_core::testing::sync_context;
    use pretty_assertions::assert_eq;
    use serde_json::{Value, json};
    use std::time::Duration;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn conn(extra: &str, auth: &str) -> ConnectionConfig {
        let text = format!(
            "[[connections]]\nid = \"c1\"\nprovider = \"json\"\nauth = {{ method = \"{auth}\" }}\n{extra}\n"
        );
        Config::from_toml_str(&text).unwrap().connections.remove(0)
    }

    fn paths(errors: Vec<ConfigError>) -> Vec<String> {
        errors.into_iter().map(|e| e.path).collect()
    }

    fn secrets() -> Arc<dyn SecretStore> {
        let s = MemorySecretStore::new();
        s.set("c1", "Bearer s3cret").unwrap();
        Arc::new(s)
    }

    fn at(min: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 9, 10, min, 0).unwrap()
    }

    struct Harness {
        server: MockServer,
        conn: Arc<dyn Connection>,
        ctx: SyncContext,
    }

    async fn harness(extra: &str, auth: &str) -> Harness {
        let server = MockServer::start().await;
        let cfg = conn(
            &format!(
                "url = \"{}/status\"\npath = \"/data/n\"\n{extra}",
                server.uri()
            ),
            auth,
        );
        let conn = JsonProviderFactory.connect(&cfg, secrets()).unwrap();
        let me = Identity {
            id: "h".into(),
            display_name: "h".into(),
            unique_name: "h".into(),
            group_ids: vec![],
        };
        let (ctx, _) = sync_context(cfg, me, at(0), Some(at(0)), false);
        Harness { server, conn, ctx }
    }

    impl Harness {
        async fn serve(&self, status: u16, body: Value) {
            self.server.reset().await;
            Mock::given(method("GET"))
                .and(path("/status"))
                .respond_with(ResponseTemplate::new(status).set_body_json(body))
                .mount(&self.server)
                .await;
        }

        async fn poll(&self, minute: u32) -> Result<Vec<Event>, ProviderError> {
            let ctx = SyncContext {
                server_now: at(minute),
                ..self.ctx.clone()
            };
            let mut sources = self.conn.sources();
            let out: PollOutcome = sources[0].poll(&ctx).await?;
            Ok(out.events)
        }
    }

    fn doc(n: Value) -> Value {
        json!({"data": {"n": n}})
    }

    #[test]
    fn descriptor_declares_fields_auth_and_source() {
        let reg = ProviderRegistry::new(vec![Arc::new(JsonProviderFactory)]);
        let d = serde_json::to_value(reg.descriptors()).unwrap();
        assert_eq!(d[0]["kind"], "json");
        assert_eq!(d[0]["displayName"], "JSON watch");
        let keys: Vec<&str> = d[0]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["key"].as_str().unwrap())
            .collect();
        assert_eq!(
            keys,
            ["url", "path", "label", "mode", "op", "value", "header_name"]
        );
        let auth = d[0]["authMethods"].as_array().unwrap();
        assert_eq!(auth[0]["id"], "none");
        assert!(auth[0]["secret"].is_null());
        assert_eq!(auth[1]["id"], "header");
        let sources = JsonProviderFactory.sources();
        assert_eq!(sources[0].name, "watch");
        assert_eq!(
            sources[0].event_types,
            [ev::WATCH_CHANGED, ev::WATCH_MATCHED]
        );
    }

    #[test]
    fn validation_reports_each_bad_setting() {
        let f = JsonProviderFactory;
        let ok = |extra: &str, auth: &str| f.validate(&conn(extra, auth));
        assert!(ok("url = \"https://example.com/s\"\npath = \"/a/b\"", "none").is_empty());
        assert!(
            ok(
                "url = \"https://example.com/s?x=1\"\npath = \"/a\"\nmode = \"threshold\"\nop = \">=\"\nvalue = 3",
                "header"
            )
            .is_empty()
        );
        assert!(ok("url = \"http://localhost:9/s\"\npath = \"/a\"", "none").is_empty());
        assert_eq!(paths(ok("path = \"/a\"", "none")), ["url"]);
        assert_eq!(
            paths(ok("url = \"http://example.com/s\"\npath = \"/a\"", "none")),
            ["url"]
        );
        assert_eq!(
            paths(ok(
                "url = \"https://u:p@example.com/s\"\npath = \"/a\"",
                "none"
            )),
            ["url"]
        );
        assert_eq!(
            paths(ok(
                "url = \"https://example.com/s#f\"\npath = \"/a\"",
                "none"
            )),
            ["url"]
        );
        assert_eq!(
            paths(ok("url = \"https://example.com/s\"", "none")),
            ["path"]
        );
        assert_eq!(
            paths(ok(
                "url = \"https://example.com/s\"\npath = \"a.b\"",
                "none"
            )),
            ["path"]
        );
        let base = "url = \"https://example.com/s\"\npath = \"/a\"\n";
        assert_eq!(paths(ok(&format!("{base}mode = \"x\""), "none")), ["mode"]);
        assert_eq!(
            paths(ok(&format!("{base}mode = \"threshold\""), "none")),
            ["op", "value"]
        );
        assert_eq!(
            paths(ok(
                &format!("{base}mode = \"threshold\"\nop = \"~\"\nvalue = \"abc\""),
                "none"
            )),
            ["op", "value"]
        );
        assert_eq!(
            paths(ok(
                &format!("{base}mode = \"regex\"\nvalue = \"(\""),
                "none"
            )),
            ["value"]
        );
        assert_eq!(
            paths(ok(&format!("{base}mode = \"regex\""), "none")),
            ["value"]
        );
        assert_eq!(
            paths(ok(&format!("{base}header_name = \"bad name\""), "header")),
            ["header_name"]
        );
        assert_eq!(paths(ok(base, "token")), ["auth.method"]);
    }

    #[tokio::test]
    async fn change_mode_seeds_then_reports_differences() {
        let h = harness("", "none").await;
        h.serve(200, doc(json!("ok"))).await;
        assert!(h.poll(1).await.unwrap().is_empty());
        assert!(h.poll(2).await.unwrap().is_empty());
        h.serve(200, doc(json!("down"))).await;
        let events = h.poll(3).await.unwrap();
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.event_type, ev::WATCH_CHANGED);
        assert_eq!(e.title, "127.0.0.1: down");
        assert_eq!(e.subtitle.as_deref(), Some("was ok"));
        assert_eq!(
            e.id,
            "c1:watch:changed:".to_string() + &at(3).timestamp_millis().to_string()
        );
        assert_eq!(e.subject_key, "c1:watch");
        assert_eq!(
            e.url.as_deref(),
            Some(format!("{}/status", h.server.uri()).as_str())
        );
        assert_eq!(
            e.data,
            json!({
                "label": "127.0.0.1",
                "url": format!("{}/status", h.server.uri()),
                "path": "/data/n",
                "from": "ok",
                "to": "down"
            })
        );
        assert!(h.poll(4).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn poll_without_a_watermark_seeds_over_stored_state() {
        let h = harness("", "none").await;
        h.serve(200, doc(json!("ok"))).await;
        assert!(h.poll(1).await.unwrap().is_empty());
        h.serve(200, doc(json!("down"))).await;
        let seed = SyncContext {
            watermark: None,
            ..h.ctx.clone()
        };
        let out = h.conn.sources()[0].poll(&seed).await.unwrap();
        assert!(out.events.is_empty());
        assert!(h.poll(3).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn threshold_fires_on_the_rising_edge_and_clears() {
        let h = harness(
            "label = \"Queue\"\nmode = \"threshold\"\nop = \">\"\nvalue = 100",
            "none",
        )
        .await;
        h.serve(200, doc(json!(50))).await;
        assert!(h.poll(1).await.unwrap().is_empty());
        h.serve(200, doc(json!(150))).await;
        let events = h.poll(2).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_type, ev::WATCH_MATCHED);
        assert_eq!(events[0].title, "Queue matched: 150");
        assert_eq!(events[0].data["op"], ">");
        assert_eq!(events[0].data["value"], "100");
        assert_eq!(events[0].data["from"], 50);
        h.serve(200, doc(json!(200))).await;
        assert!(h.poll(3).await.unwrap().is_empty());
        h.serve(200, doc(json!("90"))).await;
        let events = h.poll(4).await.unwrap();
        assert_eq!(events[0].event_type, ev::WATCH_CHANGED);
        assert_eq!(events[0].data["cleared"], true);
        assert_eq!(events[0].title, "Queue: 90");
        assert!(h.poll(5).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn seeding_inside_the_condition_is_silent() {
        let h = harness("mode = \"threshold\"\nop = \"<=\"\nvalue = 5", "none").await;
        h.serve(200, doc(json!(1))).await;
        assert!(h.poll(1).await.unwrap().is_empty());
        assert!(h.poll(2).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn regex_mode_matches_the_text_form() {
        let h = harness("mode = \"regex\"\nvalue = \"^(major|critical)$\"", "none").await;
        h.serve(200, doc(json!("none"))).await;
        assert!(h.poll(1).await.unwrap().is_empty());
        h.serve(200, doc(json!("minor"))).await;
        assert!(h.poll(2).await.unwrap().is_empty());
        h.serve(200, doc(json!("major"))).await;
        let events = h.poll(3).await.unwrap();
        assert_eq!(events[0].event_type, ev::WATCH_MATCHED);
        assert_eq!(events[0].data["op"], "matches");
        assert_eq!(events[0].data["value"], "^(major|critical)$");
        assert!(h.poll(4).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn threshold_on_a_non_number_is_an_error() {
        let h = harness("mode = \"threshold\"\nop = \">\"\nvalue = 1", "none").await;
        h.serve(200, doc(json!("abc"))).await;
        let err = h.poll(1).await.unwrap_err();
        assert!(
            matches!(&err, ProviderError::Other(m) if m.contains("not a number")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn missing_path_and_bad_bodies_are_transient_and_keep_state() {
        let h = harness("", "none").await;
        h.serve(200, doc(json!("ok"))).await;
        h.poll(1).await.unwrap();
        h.serve(200, json!({"other": 1})).await;
        assert!(matches!(h.poll(2).await, Err(ProviderError::Transient(_))));
        h.server.reset().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string("<html>"))
            .mount(&h.server)
            .await;
        assert!(matches!(h.poll(3).await, Err(ProviderError::Transient(_))));
        h.serve(200, doc(json!("ok"))).await;
        assert!(h.poll(4).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn oversized_response_is_refused() {
        let h = harness("", "none").await;
        let big = "x".repeat(crate::client::MAX_BODY_BYTES + 10);
        h.serve(200, doc(json!(big))).await;
        let err = h.poll(1).await.unwrap_err();
        assert!(
            matches!(&err, ProviderError::Transient(m) if m.contains("larger")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn header_auth_sends_the_secret_and_none_sends_nothing() {
        let h = harness("header_name = \"X-Api-Key\"", "header").await;
        Mock::given(method("GET"))
            .and(path("/status"))
            .and(header("x-api-key", "Bearer s3cret"))
            .respond_with(ResponseTemplate::new(200).set_body_json(doc(json!(1))))
            .expect(1)
            .mount(&h.server)
            .await;
        h.poll(1).await.unwrap();

        let h = harness("", "header").await;
        Mock::given(method("GET"))
            .and(path("/status"))
            .and(header("authorization", "Bearer s3cret"))
            .respond_with(ResponseTemplate::new(200).set_body_json(doc(json!(1))))
            .expect(1)
            .mount(&h.server)
            .await;
        h.poll(1).await.unwrap();

        let h = harness("", "none").await;
        Mock::given(method("GET"))
            .and(path("/status"))
            .respond_with(ResponseTemplate::new(200).set_body_json(doc(json!(1))))
            .mount(&h.server)
            .await;
        h.poll(1).await.unwrap();
        let reqs = h.server.received_requests().await.unwrap();
        assert!(reqs[0].headers.get("authorization").is_none());
    }

    #[tokio::test]
    async fn header_auth_without_a_secret_is_missing_credentials() {
        let server = MockServer::start().await;
        let cfg = conn(
            &format!("url = \"{}/status\"\npath = \"/a\"", server.uri()),
            "header",
        );
        let c = JsonProviderFactory
            .connect(&cfg, Arc::new(MemorySecretStore::new()))
            .unwrap();
        assert!(matches!(
            c.identify().await,
            Err(ProviderError::MissingCredentials)
        ));
    }

    #[tokio::test]
    async fn http_errors_map_to_provider_errors() {
        let h = harness("", "none").await;
        h.serve(401, json!({})).await;
        assert_eq!(h.poll(1).await.unwrap_err(), ProviderError::Unauthorized);
        h.serve(403, json!("nope")).await;
        assert!(matches!(h.poll(1).await, Err(ProviderError::Forbidden(_))));
        h.serve(404, json!({})).await;
        assert!(matches!(h.poll(1).await, Err(ProviderError::NotFound(_))));
        h.serve(503, json!({})).await;
        assert!(matches!(h.poll(1).await, Err(ProviderError::Transient(_))));
        h.serve(418, json!({})).await;
        assert!(matches!(h.poll(1).await, Err(ProviderError::Other(_))));
        h.server.reset().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "7"))
            .mount(&h.server)
            .await;
        assert_eq!(
            h.poll(1).await.unwrap_err(),
            ProviderError::Throttled {
                retry_after: Duration::from_secs(7)
            }
        );
        h.server.reset().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(302).insert_header("location", "https://example.org/x"),
            )
            .mount(&h.server)
            .await;
        assert!(matches!(h.poll(1).await, Err(ProviderError::Other(_))));
    }

    #[tokio::test]
    async fn identify_checks_the_path() {
        let h = harness("label = \"Site\"", "none").await;
        h.serve(200, doc(json!(1))).await;
        let me = h.conn.identify().await.unwrap();
        assert_eq!(me.display_name, "Site");
        assert_eq!(me.unique_name, "127.0.0.1");
        h.serve(200, json!({"x": 1})).await;
        assert!(matches!(
            h.conn.identify().await,
            Err(ProviderError::Config(_))
        ));
        assert_eq!(h.conn.auth_method(), "none");
    }
}
