use std::collections::HashMap;
use std::sync::Arc;

mod allow_list;
mod error;

pub use allow_list::{EVENTS, PERSON_FIELDS};

pub use error::*;

/// PostHog's European ingestion host. Both the Mac app and the CLI send here.
pub const EU_POSTHOG_HOST: &str = "https://eu.i.posthog.com";

use posthog_rs::{ClientOptions, Event};

fn is_valid_session_id(value: &str) -> bool {
    let mut parts = value.split('-');
    let lengths = [8usize, 4, 4, 4, 12];
    value.len() == 36
        && lengths.into_iter().all(|len| {
            parts.next().is_some_and(|part| {
                part.len() == len && part.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        })
        && parts.next().is_none()
}

fn is_sensitive_property(key: &str, value: &serde_json::Value) -> bool {
    let key = key.to_ascii_lowercase();
    if key == "bundle_id" {
        return false;
    }
    if matches!(key.as_str(), "has_email" | "has_event_id") && value.is_boolean() {
        return false;
    }
    matches!(
        key.as_str(),
        "email"
            | "address"
            | "condition"
            | "contact"
            | "customer_id"
            | "diagnosis"
            | "error"
            | "health"
            | "medical"
            | "name"
            | "user_id"
            | "account_id"
            | "team_id"
            | "session_id"
            | "file_id"
            | "note_id"
            | "meeting_id"
            | "transcript"
            | "title"
            | "prompt"
            | "content"
            | "body"
            | "text"
            | "message"
            | "participant"
            | "patient"
            | "request"
            | "response"
            | "speaker"
            | "ip"
            | "ip_address"
            | "url"
            | "path"
            | "query"
    ) || key.ends_with("_id")
        || key.ends_with("_email")
        || key.ends_with("_url")
        || key.ends_with("_path")
}

/// Keeps only the properties the allow-list names for this event, then runs the content checks.
fn allowed_properties(
    event: &str,
    properties: &HashMap<String, serde_json::Value>,
) -> HashMap<String, serde_json::Value> {
    let Some(keys) = allow_list::allowed(event) else {
        return HashMap::new();
    };
    let kept = properties
        .iter()
        .filter(|(key, _)| {
            allow_list::COMMON.contains(&key.as_str()) || keys.contains(&key.as_str())
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    sanitized_properties(&kept)
}

fn sanitized_properties(
    properties: &HashMap<String, serde_json::Value>,
) -> HashMap<String, serde_json::Value> {
    properties
        .iter()
        .filter_map(|(key, value)| {
            sanitized_entry(key, value, true).map(|value| (key.clone(), value))
        })
        .collect()
}

fn sanitized_entry(
    key: &str,
    value: &serde_json::Value,
    allow_revision: bool,
) -> Option<serde_json::Value> {
    // No person profiles and no identify calls: approved fields travel on the event itself.
    if matches!(
        key,
        "$set" | "$set_once" | "$identify" | "$groupidentify" | "$groups" | "$group_set"
    ) {
        return None;
    }
    if is_sensitive_property(key, value) {
        return None;
    }
    match key {
        "serving_revision" if allow_revision => value
            .as_str()
            .filter(|revision| {
                revision.len() == 40 && revision.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            .map(|revision| serde_json::Value::String(revision.to_string())),
        "git_hash" if allow_revision => value
            .as_str()
            .filter(|hash| is_safe_git_hash(hash))
            .map(|hash| serde_json::Value::String(hash.to_string())),
        "account_created_date" | "trial_end_date" | "created_at" => match value {
            serde_json::Value::Null => Some(serde_json::Value::Null),
            serde_json::Value::String(ts) if is_safe_rfc3339_timestamp(ts) => {
                Some(serde_json::Value::String(ts.clone()))
            }
            _ => None,
        },
        "$ai_model" | "llm_model" | "stt_model" | "current_llm_model" | "current_stt_model" => {
            match value {
                serde_json::Value::Null => Some(serde_json::Value::Null),
                serde_json::Value::String(model) if is_safe_model_id(model) => {
                    Some(serde_json::Value::String(model.clone()))
                }
                _ => None,
            }
        }
        _ => sanitized_value(value),
    }
}

fn sanitized_value(value: &serde_json::Value) -> Option<serde_json::Value> {
    match value {
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {
            Some(value.clone())
        }
        serde_json::Value::String(value) => {
            is_safe_analytics_string(value).then(|| serde_json::Value::String(value.clone()))
        }
        serde_json::Value::Array(values) => values
            .iter()
            .map(sanitized_value)
            .collect::<Option<Vec<_>>>()
            .map(serde_json::Value::Array),
        serde_json::Value::Object(values) => Some(serde_json::Value::Object(
            values
                .iter()
                .filter_map(|(key, value)| {
                    sanitized_entry(key, value, false).map(|value| (key.clone(), value))
                })
                .collect(),
        )),
    }
}

fn is_safe_git_hash(value: &str) -> bool {
    ((7..=40).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        || is_safe_analytics_string(value)
}

fn is_safe_rfc3339_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() < 20 || bytes.len() > 35 {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| {
        bytes
            .get(range)
            .is_some_and(|slice| slice.iter().all(u8::is_ascii_digit))
    };
    if !(digits(0..4)
        && bytes[4] == b'-'
        && digits(5..7)
        && bytes[7] == b'-'
        && digits(8..10)
        && matches!(bytes[10], b'T' | b't')
        && digits(11..13)
        && bytes[13] == b':'
        && digits(14..16)
        && bytes[16] == b':'
        && digits(17..19))
    {
        return false;
    }
    let mut rest = &bytes[19..];
    if let Some(after_dot) = rest.strip_prefix(b".") {
        let frac_len = after_dot
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if !(1..=9).contains(&frac_len) {
            return false;
        }
        rest = &after_dot[frac_len..];
    }
    matches!(rest, [b'Z' | b'z'])
        || (rest.len() == 6
            && matches!(rest[0], b'+' | b'-')
            && rest[1].is_ascii_digit()
            && rest[2].is_ascii_digit()
            && rest[3] == b':'
            && rest[4].is_ascii_digit()
            && rest[5].is_ascii_digit())
}

fn has_secret_prefix(lower: &str) -> bool {
    [
        "sk-",
        "sk_",
        "pk_",
        "hf_",
        "phc_",
        "phx_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_", // gitleaks:allow a prefix to redact, not a key
        "glpat-",
        "gsk_",
        "r8_",
        "xox",
        "aiza",
        "akia",
        "bearer",
        "sb_",
        "eyj",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

fn is_safe_model_id(value: &str) -> bool {
    if value == "System Language Model" {
        return true;
    }
    let body = if let Some(alias) = value.strip_prefix('~') {
        let Some((provider, model)) = alias.split_once('/') else {
            return false;
        };
        if provider.is_empty() || model.is_empty() || model.contains('/') {
            return false;
        }
        alias
    } else {
        value
    };
    let lower = body.to_ascii_lowercase();
    !body.is_empty()
        && value.len() <= 96
        && body.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':' | b'/')
        })
        && !body.starts_with('/')
        && !body.contains("..")
        && !body.contains(":/")
        && !is_valid_session_id(body)
        && (body.len() < 32 || !body.bytes().all(|byte| byte.is_ascii_hexdigit()))
        && !has_secret_prefix(&lower)
        && body
            .split(['-', '_', '/', '.', ':'])
            .all(|segment| segment.len() <= 20)
}

fn is_safe_analytics_string(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 96
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'_' | b'-' | b'.' | b':' | b'/' | b'{' | b'}' | b'<' | b'>'
                )
        })
        && !value.starts_with('/')
        && !value.contains("..")
        && !looks_like_jwt(value)
        && (value.len() < 32
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')))
}

/// Three dot-separated base64url parts: a signed token, whose length rule above doesn't catch
/// because the dots make it look like an identifier.
fn looks_like_jwt(value: &str) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| {
            part.len() >= 8
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        })
}

fn is_safe_event_name(value: &str) -> bool {
    let body = value.strip_prefix('$').unwrap_or(value);
    !body.is_empty()
        && value.len() <= 64
        && body.bytes().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(byte, b'_' | b'-' | b'.' | b':')
        })
        && !body.contains("..")
        && !is_valid_session_id(body)
        && (body.len() < 32 || !body.bytes().all(|byte| byte.is_ascii_hexdigit()))
        && !has_secret_prefix(body)
        && (body.len() < 32
            || (body.contains('_')
                && body.split('_').all(|segment| {
                    !segment.is_empty()
                        && segment.len() <= 16
                        && segment.bytes().all(|byte| byte.is_ascii_lowercase())
                })))
}

fn safe_event_name(value: &str) -> &str {
    if is_safe_event_name(value) {
        value
    } else {
        "analytics_event"
    }
}

struct PosthogState {
    client: posthog_rs::Client,
}

struct LazyPosthogClient {
    api_key: String,
    endpoint: Option<String>,
    state: tokio::sync::OnceCell<PosthogState>,
}

impl LazyPosthogClient {
    fn new(api_key: String, endpoint: Option<String>) -> Self {
        Self {
            api_key,
            endpoint,
            state: tokio::sync::OnceCell::new(),
        }
    }

    async fn get(&self) -> &PosthogState {
        self.state
            .get_or_init(|| {
                let key = self.api_key.clone();
                let endpoint = self.endpoint.clone();
                async move {
                    let client = match endpoint.as_deref() {
                        Some(endpoint) => posthog_rs::client((key.as_str(), endpoint)).await,
                        None => posthog_rs::client(ClientOptions::from(key.as_str())).await,
                    };
                    PosthogState { client }
                }
            })
            .await
    }
}

#[derive(Clone)]
pub struct AnalyticsClient {
    posthog: Option<Arc<LazyPosthogClient>>,
    event_properties: HashMap<String, serde_json::Value>,
}

#[derive(Default)]
pub struct AnalyticsClientBuilder {
    posthog_key: Option<String>,
    posthog_endpoint: Option<String>,
    event_properties: HashMap<String, serde_json::Value>,
}

impl AnalyticsClientBuilder {
    pub fn with_event_property(
        mut self,
        key: impl Into<String>,
        value: impl Into<serde_json::Value>,
    ) -> Self {
        self.event_properties.insert(key.into(), value.into());
        self
    }

    pub fn with_posthog(mut self, key: impl Into<String>) -> Self {
        self.posthog_key = Some(key.into());
        self.posthog_endpoint = Some(EU_POSTHOG_HOST.to_owned());
        self
    }

    pub fn with_posthog_endpoint(
        mut self,
        key: impl Into<String>,
        endpoint: impl Into<String>,
    ) -> Self {
        self.posthog_key = Some(key.into());
        self.posthog_endpoint = Some(endpoint.into());
        self
    }

    pub fn build(self) -> AnalyticsClient {
        let endpoint = self.posthog_endpoint;
        let posthog = self
            .posthog_key
            .map(|key| Arc::new(LazyPosthogClient::new(key, endpoint)));
        AnalyticsClient {
            posthog,
            event_properties: sanitized_properties(&self.event_properties),
        }
    }
}

/// Crashes and failed steps go to PostHog's Error tracking as `$exception` events. Only the
/// allow-listed fields become the exception's type and value; panic messages and error text
/// never reach this sink.
fn exception_list(
    event: &str,
    properties: &HashMap<String, serde_json::Value>,
) -> Option<serde_json::Value> {
    let (kind, key) = match event {
        "app_crash" => ("app_crash", "location"),
        "operational_error" => ("operational_error", "operation"),
        _ => return None,
    };
    let value = properties
        .get(key)
        .cloned()
        .unwrap_or_else(|| serde_json::Value::String(kind.to_owned()));
    Some(serde_json::json!([{ "type": kind, "value": value }]))
}

impl AnalyticsClient {
    async fn capture(&self, state: &PosthogState, mut event: Event) -> Result<(), Error> {
        // No location lookup from the connection's IP; no IP is ever sent.
        let _ = event.insert_prop("$geoip_disable", true);
        for (key, value) in &self.event_properties {
            let _ = event.insert_prop(key, value);
        }
        // Keep no PostHog person profile for anyone: events are anonymous and approved context
        // travels in the event's properties.
        let _ = event.insert_prop("$process_person_profile", false);
        state.client.capture(event).await?;
        Ok(())
    }

    pub async fn event(
        &self,
        distinct_id: impl Into<String>,
        payload: AnalyticsPayload,
    ) -> Result<(), Error> {
        let distinct_id = distinct_id.into();

        if allow_list::allowed(&payload.event).is_none() {
            tracing::debug!(
                event.name = safe_event_name(&payload.event),
                "analytics_event_not_on_allow_list"
            );
            return Ok(());
        }
        if let Some(lazy) = &self.posthog {
            let state = lazy.get().await;
            let properties = allowed_properties(&payload.event, &payload.props);
            let exception = exception_list(&payload.event, &properties);
            let name = if exception.is_some() {
                "$exception"
            } else {
                safe_event_name(&payload.event)
            };
            let mut event = Event::new(name, &distinct_id);
            for (key, value) in properties {
                let _ = event.insert_prop(key, value);
            }
            if let Some(list) = exception {
                let _ = event.insert_prop("$exception_list", list);
            }
            if let Some(session_id) = payload
                .props
                .get("$session_id")
                .and_then(|value| value.as_str())
                .filter(|value| is_valid_session_id(value))
            {
                let _ = event.insert_prop("$session_id", session_id);
            }
            self.capture(state, event).await?;
        } else {
            tracing::info!(
                event.name = safe_event_name(&payload.event),
                "analytics_backend_unavailable"
            );
        }

        Ok(())
    }

    /// Person profiles are off. Approved person fields travel on each event instead, so this
    /// does not send a `$set` or `$set_once` event.
    pub async fn set_properties(
        &self,
        _distinct_id: impl Into<String>,
        _payload: PropertiesPayload,
    ) -> Result<(), Error> {
        Ok(())
    }
}

pub trait ToAnalyticsPayload {
    fn to_analytics_payload(&self) -> AnalyticsPayload;

    fn to_analytics_properties(&self) -> Option<PropertiesPayload> {
        None
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct AnalyticsPayload {
    pub event: String,
    #[serde(flatten)]
    pub props: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PropertiesPayload {
    #[serde(default)]
    pub set: HashMap<String, serde_json::Value>,
    #[serde(default)]
    pub set_once: HashMap<String, serde_json::Value>,
}

#[derive(Default)]
pub struct PropertiesPayloadBuilder {
    set: HashMap<String, serde_json::Value>,
    set_once: HashMap<String, serde_json::Value>,
}

impl PropertiesPayload {
    pub fn builder() -> PropertiesPayloadBuilder {
        PropertiesPayloadBuilder::default()
    }
}

impl PropertiesPayloadBuilder {
    pub fn set(mut self, key: impl Into<String>, value: impl Into<serde_json::Value>) -> Self {
        self.set.insert(key.into(), value.into());
        self
    }

    pub fn set_once(mut self, key: impl Into<String>, value: impl Into<serde_json::Value>) -> Self {
        self.set_once.insert(key.into(), value.into());
        self
    }

    pub fn build(self) -> PropertiesPayload {
        PropertiesPayload {
            set: self.set,
            set_once: self.set_once,
        }
    }
}

#[derive(Clone)]
pub struct AnalyticsPayloadBuilder {
    event: Option<String>,
    props: HashMap<String, serde_json::Value>,
}

impl AnalyticsPayload {
    pub fn builder(event: impl Into<String>) -> AnalyticsPayloadBuilder {
        AnalyticsPayloadBuilder {
            event: Some(event.into()),
            props: HashMap::new(),
        }
    }
}

impl AnalyticsPayloadBuilder {
    pub fn with(mut self, key: impl Into<String>, value: impl Into<serde_json::Value>) -> Self {
        self.props.insert(key.into(), value.into());
        self
    }

    pub fn build(self) -> AnalyticsPayload {
        if self.event.is_none() {
            panic!("'Event' is not specified");
        }

        AnalyticsPayload {
            event: self.event.unwrap(),
            props: self.props,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A client sending to a local mock PostHog; returns the client and the server to read back.
    async fn mock_client() -> (AnalyticsClient, wiremock::MockServer) {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let mut client = AnalyticsClientBuilder::default()
            .with_event_property("app_version", "0.0.100")
            .build();
        let lazy = LazyPosthogClient::new("test-key".into(), None);
        lazy.state
            .get_or_init(|| async {
                PosthogState {
                    client: posthog_rs::client(("test-key", server.uri().as_str())).await,
                }
            })
            .await;
        client.posthog = Some(Arc::new(lazy));
        (client, server)
    }

    async fn sent(server: &wiremock::MockServer) -> Vec<serde_json::Value> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn listed_events_keep_only_listed_properties_and_never_ask_for_location() {
        let (client, server) = mock_client().await;
        client
            .event(
                "install-1",
                AnalyticsPayload::builder("note_enhanced")
                    .with("llm_provider", "anthropic")
                    .with("is_auto", true)
                    .with("$session_id", "0194b8c7-6f21-7abc-8def-0123456789ab")
                    .with("prompt", "private-note")
                    .with("unlisted_count", 3)
                    .build(),
            )
            .await
            .unwrap();
        client
            .event(
                "install-1",
                AnalyticsPayload::builder("made_up_event")
                    .with("x", 1)
                    .build(),
            )
            .await
            .unwrap();
        let properties = PropertiesPayload::builder()
            .set("platform", "macos")
            .set("plan", "medium")
            .set("email", "person@example.com")
            .set("account_id", "acct-123")
            .set_once("channel", "stable")
            .build();
        client
            .set_properties("install-1", properties)
            .await
            .unwrap();

        let events = sent(&server).await;
        let names: Vec<_> = events
            .iter()
            .map(|event| event["event"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            ["note_enhanced"],
            "unlisted events and person updates are not sent"
        );
        for event in &events {
            assert_eq!(event["properties"]["$geoip_disable"], true, "{event}");
            assert_eq!(event["properties"]["$process_person_profile"], false);
            assert!(event["properties"].get("$set").is_none(), "{event}");
            assert!(event["properties"].get("$set_once").is_none(), "{event}");
        }
        let note = &events[0]["properties"];
        assert_eq!(note["llm_provider"], "anthropic");
        assert_eq!(note["is_auto"], true);
        assert!(note.get("prompt").is_none() && note.get("unlisted_count").is_none());
    }

    /// Secrets planted in every listed property of every listed event, in unlisted properties and
    /// in approved person fields, never reach the request body.
    #[tokio::test]
    async fn seeded_secrets_never_leave_in_any_event() {
        const SECRETS: &[&str] = &[
            // check-clean:allow-start made-up values the test plants to prove none is ever sent
            "jane.doe@example.com",
            "/Users/janedoe/Library/Application Support/Takeaway",
            "sk-ant-api03-Zq9fJ3kLmN0pQrStUvWxYz0123456789abcdef",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJhY2N0LTEyMyJ9.c2lnbmF0dXJlLWJ5dGVz", // gitleaks:allow made-up value
            "0b9c7a52-3d1e-4f6a-9b8c-7d6e5f4a3b2c",
            "Quarterly review with Dr Patel about the diagnosis",
            "https://example.com/private?token=abc",
            // check-clean:allow-end
        ];
        // Plain words pass the value check, so only the key and event filters stop these.
        const PLAIN: &[&str] = &["Patel", "standup", "jane-finetune"];
        let (client, server) = mock_client().await;
        for word in PLAIN {
            client
                .event(
                    "install-1",
                    AnalyticsPayload::builder(format!("{word}_event"))
                        .with("note", *word)
                        .build(),
                )
                .await
                .unwrap();
        }
        for (index, (event, keys)) in allow_list::EVENTS.iter().enumerate() {
            let mut builder = AnalyticsPayload::builder(*event);
            // $session_id is skipped: it only ever holds the client's own random session id, and
            // a UUID-shaped secret there is indistinguishable from one.
            let seeded = keys
                .iter()
                .chain(allow_list::COMMON)
                .filter(|key| **key != "$session_id");
            for (n, key) in seeded.enumerate() {
                builder = builder.with(*key, SECRETS[(index + n) % SECRETS.len()]);
            }
            for (n, secret) in SECRETS.iter().chain(PLAIN).enumerate() {
                builder = builder.with(format!("leak_{index}_{n}"), *secret);
            }
            client.event("install-1", builder.build()).await.unwrap();
        }

        let bodies = server.received_requests().await.unwrap();
        assert_eq!(bodies.len(), allow_list::EVENTS.len());
        for request in bodies {
            let body = String::from_utf8_lossy(&request.body);
            for secret in SECRETS.iter().chain(PLAIN) {
                assert!(!body.contains(secret), "{secret} leaked in {body}");
            }
        }
    }

    /// "Report a problem" goes to our own server, never to PostHog, so no event can carry it.
    #[test]
    fn a_problem_report_is_never_an_analytics_event() {
        assert!(
            !allow_list::EVENTS
                .iter()
                .any(|(event, _)| *event == "problem_report")
        );
        let mut properties = HashMap::new();
        properties.insert("report".to_owned(), serde_json::json!("It broke"));
        assert!(allowed_properties("problem_report", &properties).is_empty());
        assert!(allowed_properties("app_crash", &properties).is_empty());
    }

    #[tokio::test]
    async fn crashes_and_failed_steps_are_exception_events_without_message_text() {
        let (client, server) = mock_client().await;
        // Deliver through the allow-list sink as the app does.
        client
            .event(
                "install-1",
                AnalyticsPayload::builder("app_crash")
                    .with("location", "capture.rs:5980")
                    .with("message", "panic with private meeting title")
                    .build(),
            )
            .await
            .unwrap();
        client
            .event(
                "install-1",
                AnalyticsPayload::builder("operational_error")
                    .with("operation", "upload")
                    .with("stage", "transcode")
                    .with("provider", "takeaway")
                    .with("status_code", 502)
                    .with("error", "error text with secret")
                    .with("message", "message text with secret")
                    .build(),
            )
            .await
            .unwrap();
        let events = sent(&server).await;
        assert_eq!(events.len(), 2, "{events:#?}");
        for event in &events {
            assert_eq!(event["event"], "$exception", "{event}");
            let raw = event.to_string();
            assert!(!raw.contains("private meeting title"), "{raw}");
            assert!(!raw.contains("error text with secret"), "{raw}");
            assert!(!raw.contains("message text with secret"), "{raw}");
            assert!(event["properties"].get("message").is_none(), "{event}");
            assert!(event["properties"].get("error").is_none(), "{event}");
        }
        assert_eq!(
            events[0]["properties"]["$exception_list"],
            serde_json::json!([{ "type": "app_crash", "value": "capture.rs:5980" }])
        );
        assert_eq!(
            events[1]["properties"]["$exception_list"],
            serde_json::json!([{ "type": "operational_error", "value": "upload" }])
        );
        assert_eq!(events[1]["properties"]["operation"], "upload");
        assert_eq!(events[1]["properties"]["stage"], "transcode");
        assert_eq!(events[1]["properties"]["provider"], "takeaway");
        assert_eq!(events[1]["properties"]["status_code"], 502);
    }

    #[test]
    fn the_default_posthog_host_is_the_eu_cloud() {
        assert_eq!(EU_POSTHOG_HOST, "https://eu.i.posthog.com");
        let client = AnalyticsClientBuilder::default()
            .with_posthog("phc_test")
            .build();
        let lazy = client.posthog.expect("a client with the key");
        assert_eq!(lazy.endpoint.as_deref(), Some(EU_POSTHOG_HOST));
    }

    #[test]
    fn no_listed_property_can_carry_an_account_or_a_person() {
        for field in allow_list::PERSON_FIELDS {
            assert!(allow_list::COMMON.contains(field), "{field} is not common");
        }
        let names = allow_list::EVENTS
            .iter()
            .flat_map(|(event, keys)| std::iter::once(*event).chain(keys.iter().copied()))
            .chain(allow_list::COMMON.iter().copied());
        const BANNED: &[&str] = &[
            "email",
            "name",
            "user_id",
            "userid",
            "account_id",
            "account_created_date",
            "created_at",
            "trial_end",
            "trial_end_date",
            "period_end",
            "$ip",
            "$set",
            "$set_once",
            "$identify",
            "$groupidentify",
            "$groups",
            "$group_set",
        ];
        for name in names {
            assert!(
                !BANNED.contains(&name)
                    && !name.contains("account")
                    // has_email is a yes/no flag, never an address.
                    && (!name.ends_with("_email") || name.starts_with("has_"))
                    && !name.ends_with("_at")
                    && !name.ends_with("_date"),
                "{name} is on the allow-list"
            );
        }
        let mut events: Vec<_> = allow_list::EVENTS.iter().map(|(event, _)| *event).collect();
        let count = events.len();
        events.dedup();
        assert_eq!(events.len(), count, "an event is listed twice");
    }

    #[test]
    fn sensitive_properties_are_removed_at_the_sink() {
        let properties = HashMap::from([
            ("email".to_string(), serde_json::json!("person@example.com")),
            ("recording_id".to_string(), serde_json::json!("recording-1")),
            (
                "request_url".to_string(),
                serde_json::json!("https://example.com/private"),
            ),
            (
                "arbitrary_copy".to_string(),
                serde_json::json!("Jane Doe has diabetes"),
            ),
            (
                "$set".to_string(),
                serde_json::json!({
                    "email": "person@example.com",
                    "platform": "desktop"
                }),
            ),
        ]);

        assert!(
            sanitized_properties(&properties).is_empty(),
            "person profile updates are dropped"
        );
    }

    #[tokio::test]
    async fn client_preserves_boolean_flags_models_timestamps_and_long_event_names_without_tokens()
    {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        let full_sha = "7579c53809295074f346dd7c9669666435a84e65";
        let client = AnalyticsClientBuilder::default()
            .with_posthog_endpoint("test-key", server.uri())
            .build();

        let event = |name: &str, key: &str, value: serde_json::Value| {
            AnalyticsPayload::builder(name)
                .with("git_hash", full_sha)
                .with(key, value)
                .build()
        };
        for payload in [
            event("contact_created", "has_email", serde_json::json!(true)),
            event("note_created", "has_event_id", serde_json::json!(false)),
            event(
                "note_enhanced",
                "llm_model",
                "claude-sonnet-4-5-20250929-thinking".into(),
            ),
            event(
                "session_started",
                "stt_model",
                "/Users/alice/private.gguf".into(),
            ),
            event("note_enhanced", "llm_model", "hf_token_example".into()),
            event("contact_created", "has_email", "alice@example.com".into()),
            event("ghp_token", "llm_model", "fine".into()),
        ] {
            client.event("test-user", payload).await.unwrap();
        }
        let requests = server.received_requests().await.unwrap();
        let events: Vec<serde_json::Value> = requests
            .iter()
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .collect();
        assert_eq!(
            events.len(),
            6,
            "the token-shaped event name is not sent at all"
        );
        for event in &events {
            assert_eq!(event["properties"]["git_hash"], full_sha);
            assert_eq!(event["properties"]["$process_person_profile"], false);
            assert!(event["properties"].get("$set").is_none(), "{event}");
            assert!(event["properties"].get("$set_once").is_none(), "{event}");
        }
        assert_eq!(events[0]["properties"]["has_email"], true);
        assert_eq!(events[1]["properties"]["has_event_id"], false);
        assert_eq!(
            events[2]["properties"]["llm_model"],
            "claude-sonnet-4-5-20250929-thinking"
        );
        assert!(events[3]["properties"].get("stt_model").is_none());
        assert!(events[4]["properties"].get("llm_model").is_none());
        assert!(events[5]["properties"].get("has_email").is_none());
    }

    #[tokio::test]
    async fn every_event_is_personless_and_carries_approved_person_fields_on_the_event() {
        let (client, server) = mock_client().await;
        for (event, _) in allow_list::EVENTS {
            client
                .event(
                    "install-1",
                    AnalyticsPayload::builder(*event)
                        .with("plan", "medium")
                        .with("trial", "4-7")
                        .with("spoken_languages", serde_json::json!(["en", "fr"]))
                        .with("current_llm_provider", "anthropic")
                        .with("current_llm_model", "claude-sonnet-4-5-20250929-thinking")
                        .with("current_stt_provider", "deepseek")
                        .with("current_stt_model", serde_json::Value::Null)
                        .with("has_configured_ai", true)
                        .with("is_signed_up", true)
                        .with("os_version", "26.1")
                        .with("$set", serde_json::json!({"plan": "pro"}))
                        // check-clean:allow-start made-up address planted to prove it never leaves
                        .with("$set_once", serde_json::json!({"email": "a@b.co"}))
                        // check-clean:allow-end
                        .build(),
                )
                .await
                .unwrap();
        }
        let events = sent(&server).await;
        assert_eq!(events.len(), allow_list::EVENTS.len());
        for event in &events {
            let properties = event["properties"].as_object().unwrap();
            assert_eq!(
                properties.get("$process_person_profile"),
                Some(&serde_json::json!(false)),
                "{event}"
            );
            assert!(!properties.contains_key("$set"), "{event}");
            assert!(!properties.contains_key("$set_once"), "{event}");
            assert!(!event.to_string().contains("$set"), "{event}");
            assert_eq!(properties["plan"], "medium", "{event}");
            assert_eq!(properties["trial"], "4-7", "{event}");
            assert_eq!(
                properties["spoken_languages"],
                serde_json::json!(["en", "fr"]),
                "{event}"
            );
            assert_eq!(properties["current_llm_provider"], "anthropic", "{event}");
            assert_eq!(
                properties["current_llm_model"], "claude-sonnet-4-5-20250929-thinking",
                "{event}"
            );
            assert_eq!(properties["current_stt_provider"], "deepseek", "{event}");
            assert!(properties["current_stt_model"].is_null(), "{event}");
            assert_eq!(properties["has_configured_ai"], true, "{event}");
            assert_eq!(properties["is_signed_up"], true, "{event}");
            assert_eq!(properties["os_version"], "26.1", "{event}");
        }
    }
}
