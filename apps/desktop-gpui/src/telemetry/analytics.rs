use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value, json};
use takeaway_analytics::{
    AnalyticsClient, AnalyticsClientBuilder, AnalyticsPayload, PERSON_FIELDS,
};
use takeaway_desktop_identity::Channel;
use tokio::sync::Semaphore;

use crate::product::settings::Snapshot;

const MAX_CONCURRENT_EVENTS: usize = 32;
const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const MAX_DURATION: Duration = Duration::from_secs(24 * 60 * 60);
/// An empty file in the data folder once `app_first_opened` is delivered.
const FIRST_OPENED_MARKER: &str = "app-first-opened";
const INSTALL_ID_FILE: &str = "analytics-install-id";

/// The anonymous id usage events are sent under: random, made once per install and kept in the
/// app's folder, replaced on sign-out. Never the hardware fingerprint, which follows a Mac across
/// reinstalls and accounts.
struct InstallId {
    path: Option<PathBuf>,
    id: Mutex<String>,
}

impl InstallId {
    fn load(path: Option<PathBuf>) -> Self {
        let stored = path
            .as_deref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|id| id.trim().to_owned())
            .filter(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let install = Self {
            path,
            id: Mutex::new(String::new()),
        };
        match stored {
            Some(id) => {
                *install
                    .id
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner()) = id
            }
            None => install.reset(),
        }
        install
    }

    fn get(&self) -> String {
        self.id
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    /// A new random id, so nothing sent afterwards joins what was sent before.
    fn reset(&self) {
        let id = uuid::Uuid::new_v4().simple().to_string();
        if let Some(path) = &self.path
            && let Err(error) = std::fs::write(path, &id)
        {
            tracing::debug!(%error, "analytics install id was not saved");
        }
        *self.id.lock().unwrap_or_else(|poison| poison.into_inner()) = id;
    }
}

/// Model and provider names leave only if Takeaway ships them. Anything else (a local model the
/// person named, a custom provider) goes as "custom": it could be a name or a project.
fn catalogued(key: &str, value: Value) -> Value {
    use crate::product::provider_catalog as catalog;
    let Value::String(text) = &value else {
        return value;
    };
    let known = if key.ends_with("provider") {
        catalog::STT
            .iter()
            .chain(catalog::LLM)
            .any(|info| info.id == text)
    } else if key.ends_with("model") {
        text == catalog::APPLE_FOUNDATION_MODEL
            || catalog::TAKEAWAY_LLM_MODELS
                .iter()
                .any(|(id, _)| id == text)
            || catalog::STT
                .iter()
                .any(|info| catalog::stt_models(info.id).contains(&text.as_str()))
    } else {
        return value;
    };
    if known { value } else { json!("custom") }
}

/// How far into a trial the person is, in coarse steps: never a date.
fn trial_bucket(trial_ends_at: Option<i64>, now: i64) -> &'static str {
    match trial_ends_at.map(|end| (end - now).div_euclid(86_400)) {
        None => "none",
        Some(days) if days < 0 => "ended",
        Some(0..=3) => "0-3",
        Some(4..=7) => "4-7",
        Some(8..=14) => "8-14",
        Some(_) => "15+",
    }
}

struct SessionTracker {
    id: uuid::Uuid,
    started_at: SystemTime,
    last_activity_at: SystemTime,
}

impl SessionTracker {
    fn new(now: SystemTime) -> Self {
        Self {
            id: uuid::Uuid::now_v7(),
            started_at: now,
            last_activity_at: now,
        }
    }

    fn session_id(&mut self, now: SystemTime) -> String {
        let idle_timed_out = now
            .duration_since(self.last_activity_at)
            .is_ok_and(|elapsed| elapsed >= IDLE_TIMEOUT);
        let max_duration_reached = now
            .duration_since(self.started_at)
            .is_ok_and(|elapsed| elapsed >= MAX_DURATION);
        if now < self.started_at
            || now < self.last_activity_at
            || idle_timed_out
            || max_duration_reached
        {
            *self = Self::new(now);
        } else {
            self.last_activity_at = now;
        }
        self.id.to_string()
    }
}

struct InFlightTracker {
    state: Arc<(Mutex<usize>, Condvar)>,
}

impl InFlightTracker {
    fn new() -> Self {
        Self {
            state: Arc::new((Mutex::new(0), Condvar::new())),
        }
    }

    fn acquire(&self) -> InFlightGuard {
        let (lock, _) = &*self.state;
        let mut count = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        *count += 1;
        InFlightGuard {
            state: self.state.clone(),
        }
    }

    fn wait_idle(&self, timeout: Duration) -> bool {
        let (lock, cvar) = &*self.state;
        let count = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        let (remaining, result) = cvar
            .wait_timeout_while(count, timeout, |c| *c > 0)
            .unwrap_or_else(|poison| poison.into_inner());
        *remaining == 0 && !result.timed_out()
    }
}

struct InFlightGuard {
    state: Arc<(Mutex<usize>, Condvar)>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.state;
        let mut count = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        *count = count.saturating_sub(1);
        if *count == 0 {
            cvar.notify_all();
        }
    }
}

struct AnalyticsCore {
    client: AnalyticsClient,
    permits: Arc<Semaphore>,
    in_flight: InFlightTracker,
    first_open_marker: Option<PathBuf>,
    first_open_recorded: Arc<AtomicBool>,
    first_open_claimed: Arc<AtomicBool>,
    install_id: InstallId,
    session: Mutex<SessionTracker>,
    /// The approved anonymous person fields carried on every event instead of a PostHog person
    /// profile: plan, trial, languages, current providers and models, AI setup and account state.
    person_fields: Mutex<Map<String, Value>>,
    runtime: tokio::runtime::Handle,
    enabled: Box<dyn Fn() -> bool + Send + Sync>,
    error_reports_enabled: Box<dyn Fn() -> bool + Send + Sync>,
}

struct AnalyticsHolder {
    _runtime: tokio::runtime::Runtime,
    core: AnalyticsCore,
}

static ANALYTICS: OnceLock<AnalyticsHolder> = OnceLock::new();

pub(super) fn init(channel: Option<Channel>, root: &Path) {
    if channel.is_none() || ANALYTICS.get().is_some() {
        return;
    }
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .thread_name("analytics")
        .build()
    else {
        tracing::warn!("could not start analytics worker runtime");
        return;
    };
    let mut builder = AnalyticsClientBuilder::default();
    if let Some(key) = posthog_key() {
        builder = builder.with_posthog(key);
    }
    let core = AnalyticsCore::new(
        builder.build(),
        runtime.handle().clone(),
        Some(root.join(FIRST_OPENED_MARKER)),
        Some(root.join(INSTALL_ID_FILE)),
        Box::new(super::telemetry_enabled),
        Box::new(super::error_reports_on),
    );
    let _ = ANALYTICS.set(AnalyticsHolder {
        _runtime: runtime,
        core,
    });
}

impl AnalyticsCore {
    fn new(
        client: AnalyticsClient,
        runtime: tokio::runtime::Handle,
        first_open_marker: Option<PathBuf>,
        install_id: Option<PathBuf>,
        enabled: Box<dyn Fn() -> bool + Send + Sync>,
        error_reports_enabled: Box<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        Self {
            client,
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_EVENTS)),
            in_flight: InFlightTracker::new(),
            first_open_marker,
            first_open_recorded: Arc::new(AtomicBool::new(false)),
            first_open_claimed: Arc::new(AtomicBool::new(false)),
            install_id: InstallId::load(install_id),
            session: Mutex::new(SessionTracker::new(SystemTime::now())),
            person_fields: Mutex::new(Map::from_iter([
                ("is_signed_up".to_owned(), json!(false)),
                ("has_configured_ai".to_owned(), json!(false)),
            ])),
            runtime,
            enabled,
            error_reports_enabled,
        }
    }

    fn remember_person_fields(&self, fields: impl IntoIterator<Item = (String, Value)>) -> bool {
        let mut person = self
            .person_fields
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut changed = false;
        for (key, value) in fields {
            if !PERSON_FIELDS.contains(&key.as_str()) {
                continue;
            }
            let value = catalogued(&key, value);
            if person.get(&key) != Some(&value) {
                person.insert(key, value);
                changed = true;
            }
        }
        changed
    }

    fn enrich_usage(&self, payload: &mut AnalyticsPayload) {
        let app_version = crate::platform::package::VERSION;
        let app_id = crate::platform::package::AppIds::current().app_user_model_id;
        let session_id = self
            .session
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .session_id(SystemTime::now());
        payload
            .props
            .insert("$session_id".into(), session_id.into());
        payload
            .props
            .entry("app_version".into())
            .or_insert(app_version.into());
        payload
            .props
            .entry("surface".into())
            .or_insert("desktop".into());
        payload
            .props
            .entry("app_shell".into())
            .or_insert("gpui".into());
        payload
            .props
            .entry("analytics_schema_version".into())
            .or_insert(1.into());
        payload
            .props
            .entry("app_identifier".into())
            .or_insert(app_id.into());
        payload
            .props
            .entry("bundle_id".into())
            .or_insert(app_id.into());
        payload
            .props
            .entry("git_hash".into())
            .or_insert(env!("TAKEAWAY_GIT_SHA").into());
        payload
            .props
            .entry("os".into())
            .or_insert(std::env::consts::OS.into());
        payload
            .props
            .entry("arch".into())
            .or_insert(std::env::consts::ARCH.into());
        payload
            .props
            .entry("platform".into())
            .or_insert(std::env::consts::OS.into());
        payload
            .props
            .entry("os_version".into())
            .or_insert(takeaway_host::os_version().into());
        let person = self
            .person_fields
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        for (key, value) in person {
            payload.props.entry(key).or_insert(value);
        }
    }

    /// Error reports may be on while usage data is off, so an exception carries only build
    /// identity and its approved fields, never the person fields usage events carry.
    fn enrich_exception(&self, payload: &mut AnalyticsPayload) {
        let app_version = crate::platform::package::VERSION;
        let app_id = crate::platform::package::AppIds::current().app_user_model_id;
        payload
            .props
            .entry("app_version".into())
            .or_insert(app_version.into());
        payload
            .props
            .entry("app_identifier".into())
            .or_insert(app_id.into());
        payload
            .props
            .entry("bundle_id".into())
            .or_insert(app_id.into());
        payload
            .props
            .entry("git_hash".into())
            .or_insert(env!("TAKEAWAY_GIT_SHA").into());
        payload
            .props
            .entry("os".into())
            .or_insert(std::env::consts::OS.into());
        payload
            .props
            .entry("os_version".into())
            .or_insert(takeaway_host::os_version().into());
        payload
            .props
            .entry("arch".into())
            .or_insert(std::env::consts::ARCH.into());
    }

    fn track(&self, event: String, props: &[(&str, Value)]) -> bool {
        self.deliver(event, props)
    }

    fn is_exception_event(event: &str) -> bool {
        matches!(event, "app_crash" | "operational_error" | "$exception")
    }

    /// Usage events need the usage-data consent and error events need the error-reports consent.
    /// Checking here as well as by the caller means a path that forgets can't send.
    fn deliver(&self, event: String, props: &[(&str, Value)]) -> bool {
        if Self::is_exception_event(&event) {
            if !(self.error_reports_enabled)() {
                return false;
            }
        } else if !(self.enabled)() {
            return false;
        }
        self.dispatch(event, props)
    }

    /// The person chose to send this one crash from the crash prompt while error reports are off.
    fn deliver_explicit(&self, event: String, props: &[(&str, Value)]) -> bool {
        self.dispatch(event, props)
    }

    fn dispatch(&self, event: String, props: &[(&str, Value)]) -> bool {
        let Ok(permit) = self.permits.clone().try_acquire_owned() else {
            return false;
        };
        let guard = self.in_flight.acquire();
        let exception = Self::is_exception_event(&event);
        let mut builder = AnalyticsPayload::builder(event);
        for (key, value) in props {
            builder = builder.with(*key, catalogued(key, value.clone()));
        }
        let mut payload = builder.build();
        if exception {
            self.enrich_exception(&mut payload);
        } else {
            self.enrich_usage(&mut payload);
        }
        let client = self.client.clone();
        let install_id = self.install_id.get();
        self.runtime.spawn(async move {
            let _permit = permit;
            let _guard = guard;
            if let Err(error) = client.event(install_id, payload).await {
                tracing::debug!(%error, "analytics event delivery failed");
            }
        });
        true
    }

    /// Keeps approved person fields for events to carry. No person profile is created or updated.
    fn set_properties(&self, set: Map<String, Value>, set_once: Map<String, Value>) -> bool {
        self.remember_person_fields(set.into_iter().chain(set_once))
    }

    /// The plan and a coarse trial step, carried on every event. No account id, email or date
    /// goes with them.
    fn set_plan(&self, plan: &str, trial_ends_at: Option<i64>) -> bool {
        let trial = trial_bucket(trial_ends_at, chrono::Utc::now().timestamp());
        self.remember_person_fields([
            ("is_signed_up".to_owned(), json!(true)),
            ("plan".to_owned(), json!(plan)),
            ("trial".to_owned(), json!(trial)),
        ])
    }

    fn sync_settings_properties(&self, snapshot: &Snapshot) -> bool {
        self.remember_person_fields(settings_properties_map(snapshot))
    }

    fn track_first_open_if_needed(&self) -> bool {
        if !(self.enabled)() || self.first_open_recorded.load(Ordering::Acquire) {
            return false;
        }
        let Some(marker) = self.first_open_marker.clone() else {
            return false;
        };
        if marker.exists() {
            self.first_open_recorded.store(true, Ordering::Release);
            return false;
        }
        if self
            .first_open_claimed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        let Ok(permit) = self.permits.clone().try_acquire_owned() else {
            self.first_open_claimed.store(false, Ordering::Release);
            return false;
        };
        let guard = self.in_flight.acquire();
        let mut builder = AnalyticsPayload::builder("app_first_opened");
        builder = builder.with("first_open_marker", json!("local_install"));
        let mut payload = builder.build();
        self.enrich_usage(&mut payload);
        let client = self.client.clone();
        let recorded = self.first_open_recorded.clone();
        let claimed = self.first_open_claimed.clone();
        let install_id = self.install_id.get();
        self.runtime.spawn(async move {
            let _permit = permit;
            let _guard = guard;
            match client.event(install_id, payload).await {
                Ok(()) => {
                    recorded.store(true, Ordering::Release);
                    let persisted =
                        tokio::task::spawn_blocking(move || std::fs::write(marker, b"")).await;
                    if let Ok(Err(error)) = persisted {
                        tracing::debug!(%error, "failed to persist app_first_opened marker");
                    }
                }
                Err(error) => {
                    claimed.store(false, Ordering::Release);
                    tracing::debug!(%error, "app_first_opened event delivery failed");
                }
            }
        });
        true
    }

    /// Signed out: a new install id, so the signed-out device starts a history of its own.
    fn clear_plan(&self) {
        let mut person = self
            .person_fields
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        person.remove("plan");
        person.remove("trial");
        person.insert("is_signed_up".into(), json!(false));
        drop(person);
        self.install_id.reset();
    }

    fn flush(&self, timeout: Duration) -> bool {
        self.in_flight.wait_idle(timeout)
    }
}

fn settings_properties_map(snapshot: &Snapshot) -> Map<String, Value> {
    let spoken_languages = match snapshot.get("spoken_languages").map(|s| &s.value) {
        Some(Value::String(text)) => serde_json::from_str::<Vec<String>>(text).unwrap_or_default(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    };
    let nullable_text = |key: &str| -> Value {
        snapshot
            .get(key)
            .and_then(|s| s.value.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| Value::String(s.to_owned()))
            .unwrap_or(Value::Null)
    };
    let mut map = Map::new();
    map.insert(
        "spoken_languages".into(),
        Value::Array(spoken_languages.into_iter().map(Value::String).collect()),
    );
    map.insert(
        "current_stt_provider".into(),
        nullable_text("current_stt_provider"),
    );
    map.insert(
        "current_stt_model".into(),
        nullable_text("current_stt_model"),
    );
    map.insert(
        "current_llm_provider".into(),
        nullable_text("current_llm_provider"),
    );
    map.insert(
        "current_llm_model".into(),
        nullable_text("current_llm_model"),
    );
    map
}

pub(super) fn track(event: impl Into<String>, props: &[(&str, Value)]) {
    if let Some(holder) = ANALYTICS.get() {
        let _ = holder.core.track(event.into(), props);
    }
}

/// Sends one event after `deliver` checks its own kind's consent.
pub(super) fn send(event: impl Into<String>, props: &[(&str, Value)]) -> bool {
    ANALYTICS
        .get()
        .is_some_and(|holder| holder.core.deliver(event.into(), props))
}

/// Sends the one crash the person explicitly chose to send from the crash prompt.
pub(super) fn send_explicit(event: impl Into<String>, props: &[(&str, Value)]) -> bool {
    ANALYTICS
        .get()
        .is_some_and(|holder| holder.core.deliver_explicit(event.into(), props))
}

/// Whether this build has a PostHog client at all.
pub(super) fn can_send() -> bool {
    ANALYTICS.get().is_some()
}

pub(super) fn set_properties(set: Map<String, Value>, set_once: Map<String, Value>) {
    if let Some(holder) = ANALYTICS.get() {
        let _ = holder.core.set_properties(set, set_once);
    }
}

pub(super) fn set_plan(plan: &str, trial_ends_at: Option<i64>) {
    if let Some(holder) = ANALYTICS.get() {
        let _ = holder.core.set_plan(plan, trial_ends_at);
    }
}

pub(super) fn sync_settings_properties(snapshot: &Snapshot) {
    if let Some(holder) = ANALYTICS.get() {
        let _ = holder.core.sync_settings_properties(snapshot);
    }
}

pub(super) fn track_first_open_if_needed() {
    if let Some(holder) = ANALYTICS.get() {
        let _ = holder.core.track_first_open_if_needed();
    }
}

pub(super) fn clear_plan() {
    if let Some(holder) = ANALYTICS.get() {
        holder.core.clear_plan();
    }
    // The bundled CLI keeps its own anonymous id (apps/cli analytics_id_path); it makes a new one
    // on its next run. Here rather than in the core so tests never touch the real file.
    if let Some(cli_id) = dirs::config_dir().map(|dir| dir.join("takeaway").join("analytics-id")) {
        let _ = std::fs::remove_file(cli_id);
    }
}

pub(super) fn flush(timeout: Duration) -> bool {
    ANALYTICS
        .get()
        .is_none_or(|holder| holder.core.flush(timeout))
}

/// The PostHog key compiled into this build, if any. Without one, usage data goes nowhere.
pub(super) fn posthog_key() -> Option<&'static str> {
    option_env!("POSTHOG_API_KEY").filter(|key| key.starts_with("phc_"))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn session_tracker_keeps_active_session_and_rotates_on_timeout() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
        let mut tracker = SessionTracker::new(now);
        let first = tracker.session_id(now);
        let active = now + IDLE_TIMEOUT - Duration::from_millis(1);
        assert_eq!(tracker.session_id(active), first);
        assert_ne!(tracker.session_id(active + IDLE_TIMEOUT), first);
    }

    #[test]
    fn disabled_analytics_does_not_dispatch() {
        let rt = runtime();
        let server = rt.block_on(MockServer::start());
        rt.block_on(async {
            Mock::given(method("POST"))
                .and(path("/i/v0/e/"))
                .respond_with(ResponseTemplate::new(200))
                .mount(&server)
                .await;
        });
        let client = AnalyticsClientBuilder::default()
            .with_posthog_endpoint("phc_test", server.uri())
            .build();
        let enabled = Arc::new(AtomicBool::new(false));
        let toggle = enabled.clone();
        let core = AnalyticsCore::new(
            client,
            rt.handle().clone(),
            None,
            None,
            Box::new(move || toggle.load(Ordering::SeqCst)),
            Box::new(|| false),
        );
        assert!(!core.track("app_opened".into(), &[]));
        assert!(core.set_plan("medium", Some(chrono::Utc::now().timestamp() + 5 * 86_400)));
        assert_eq!(core.permits.available_permits(), MAX_CONCURRENT_EVENTS);
        assert_eq!(rt.block_on(server.received_requests()).unwrap().len(), 0);

        enabled.store(true, Ordering::SeqCst);
        assert!(core.track("app_opened".into(), &[]));
        assert!(core.flush(Duration::from_secs(5)));
        let requests = rt.block_on(server.received_requests()).unwrap();
        assert_eq!(requests.len(), 1);
        let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["event"], "app_opened");
        assert_eq!(body["properties"]["plan"], "medium");
        assert_eq!(body["properties"]["trial"], "4-7");
        assert_eq!(body["properties"]["is_signed_up"], true);
        assert_eq!(body["properties"]["$process_person_profile"], false);
        assert!(body["properties"].get("$set").is_none(), "{body}");
        assert!(body["properties"].get("$set_once").is_none(), "{body}");
        let raw = String::from_utf8_lossy(&requests[0].body);
        assert!(
            raw.contains(&core.install_id.get()),
            "sent under the install id: {raw}"
        );

        core.clear_plan();
        let person = core.person_fields.lock().unwrap();
        assert!(!person.contains_key("plan") && !person.contains_key("trial"));
        assert_eq!(person["is_signed_up"], json!(false));
    }

    /// Usage goes out under a random install id, kept across launches, never the hardware
    /// fingerprint, and replaced on sign-out so the signed-out device's history doesn't join the
    /// account's.
    #[test]
    fn the_install_id_is_random_kept_and_replaced_on_sign_out() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join(INSTALL_ID_FILE);
        let first = InstallId::load(Some(file.clone()));
        let id = first.get();
        assert_eq!(id.len(), 32);
        let elsewhere = tempfile::tempdir().unwrap();
        assert_ne!(
            InstallId::load(Some(elsewhere.path().join(INSTALL_ID_FILE))).get(),
            id,
            "random per install, so not derived from anything about the Mac"
        );
        assert_eq!(
            InstallId::load(Some(file.clone())).get(),
            id,
            "kept across launches"
        );

        let rt = runtime();
        let client = AnalyticsClientBuilder::default().build();
        let core = AnalyticsCore::new(
            client,
            rt.handle().clone(),
            None,
            Some(file.clone()),
            Box::new(|| true),
            Box::new(|| false),
        );
        let signed_in = core.install_id.get();
        assert_eq!(signed_in, id);
        core.clear_plan();
        let after = core.install_id.get();
        assert_ne!(after, signed_in, "sign-out starts a new id");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), after);
        assert_eq!(InstallId::load(Some(file)).get(), after);
    }

    /// A model or provider the person named themselves never leaves; only shipped names do.
    #[test]
    fn only_catalogued_models_and_providers_are_sent_by_name() {
        use crate::product::provider_catalog as catalog;
        for (key, shipped) in [
            ("llm_provider", "openrouter"),
            ("stt_provider", "deepgram"),
            ("current_llm_model", catalog::APPLE_FOUNDATION_MODEL),
            ("llm_model", catalog::TAKEAWAY_LLM_MODELS[1].0),
            ("stt_model", catalog::stt_models("openai")[0]),
        ] {
            assert_eq!(catalogued(key, json!(shipped)), json!(shipped), "{key}");
        }
        for (key, named) in [
            ("llm_model", "jane-finetune"),
            ("current_stt_model", "/Users/jane/model.gguf"),
            ("provider", "acme-internal"),
            ("current_llm_provider", "Patel"),
        ] {
            assert_eq!(catalogued(key, json!(named)), json!("custom"), "{key}");
        }
        assert_eq!(catalogued("llm_model", Value::Null), Value::Null);
        assert_eq!(catalogued("entry_point", json!("menu")), json!("menu"));
    }

    #[test]
    fn trial_steps_are_coarse_and_never_a_date() {
        let now = 1_000_000;
        assert_eq!(trial_bucket(None, now), "none");
        assert_eq!(trial_bucket(Some(now - 1), now), "ended");
        assert_eq!(trial_bucket(Some(now + 3 * 86_400), now), "0-3");
        assert_eq!(trial_bucket(Some(now + 6 * 86_400), now), "4-7");
        assert_eq!(trial_bucket(Some(now + 10 * 86_400), now), "8-14");
        assert_eq!(trial_bucket(Some(now + 40 * 86_400), now), "15+");
    }

    #[test]
    fn events_tracked_right_after_share_usage_data_is_turned_off_are_not_sent() {
        let _consent = super::super::consent_test_guard();
        let rt = runtime();
        let server = rt.block_on(MockServer::start());
        rt.block_on(async {
            Mock::given(method("POST"))
                .and(path("/i/v0/e/"))
                .respond_with(ResponseTemplate::new(200))
                .mount(&server)
                .await;
        });
        let client = AnalyticsClientBuilder::default()
            .with_posthog_endpoint("phc_test", server.uri())
            .build();
        let core = AnalyticsCore::new(
            client,
            rt.handle().clone(),
            None,
            None,
            Box::new(super::super::telemetry_enabled),
            Box::new(super::super::error_reports_on),
        );
        let dir = tempfile::tempdir().unwrap();
        futures::executor::block_on(async {
            let (settings, ready) =
                desktop_runtime::RuntimeHandle::start(desktop_runtime::Profile {
                    database: dir.path().join("library.sqlite"),
                })
                .unwrap();
            ready.receive().await.unwrap();
            super::super::opt_in(&settings, "telemetry_consent").await;
            let watch = crate::product::settings::watch(&settings)
                .unwrap()
                .receive()
                .await
                .unwrap();
            let snapshot =
                crate::product::settings::decode(&watch.snapshots.borrow().rows).unwrap();
            super::super::apply_consent(&snapshot);
            assert!(core.track("app_opened".into(), &[]));

            let saved = crate::product::settings::save(
                &settings,
                "telemetry_consent".into(),
                snapshot["telemetry_consent"].clone(),
                json!(false),
            )
            .unwrap();
            assert!(!core.track("app_started".into(), &[]));
            assert_eq!(saved.receive().await.unwrap().value, json!(false));
            assert!(!core.track("app_exit_requested".into(), &[]));
            watch.unsubscribe().await.unwrap();
            settings.shutdown().await.unwrap();
        });
        assert!(core.flush(Duration::from_secs(5)));
        let events: Vec<String> = rt
            .block_on(server.received_requests())
            .unwrap()
            .iter()
            .map(|request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                body["event"].as_str().unwrap_or_default().to_owned()
            })
            .collect();
        assert_eq!(events, ["app_opened"]);
    }

    /// Off by default and until the person opts in, nothing is sent and nothing tracked before
    /// then is held to be sent later. The setup steps before the last one must never be replayed.
    #[test]
    fn nothing_is_queued_before_opt_in_and_earlier_setup_steps_are_not_replayed() {
        let _consent = super::super::consent_test_guard();
        let rt = runtime();
        let server = rt.block_on(MockServer::start());
        rt.block_on(async {
            Mock::given(method("POST"))
                .and(path("/i/v0/e/"))
                .respond_with(ResponseTemplate::new(200))
                .mount(&server)
                .await;
        });
        let client = AnalyticsClientBuilder::default()
            .with_posthog_endpoint("phc_test", server.uri())
            .build();
        let enabled = Arc::new(AtomicBool::new(false));
        let toggle = enabled.clone();
        let core = AnalyticsCore::new(
            client,
            rt.handle().clone(),
            None,
            None,
            Box::new(move || toggle.load(Ordering::SeqCst)),
            Box::new(|| false),
        );
        for step in ["permissions", "login", "calendar"] {
            assert!(!core.track(
                "onboarding_step_viewed".into(),
                &[("step", json!(step)), ("platform", json!("macos"))]
            ));
            assert!(!core.track(
                "onboarding_step_completed".into(),
                &[("step", json!(step)), ("platform", json!("macos"))]
            ));
        }
        core.set_plan("medium", Some(chrono::Utc::now().timestamp() + 5 * 86_400));
        let snapshot = crate::product::settings::decode(&[
            json!({
                "id": "current_stt_provider",
                "value_json": "\"takeaway\"",
                "oversized": 0,
                "source_rank": 0,
            }),
            json!({
                "id": "current_llm_provider",
                "value_json": "\"anthropic\"",
                "oversized": 0,
                "source_rank": 0,
            }),
        ])
        .unwrap();
        core.sync_settings_properties(&snapshot);
        assert!(
            rt.block_on(server.received_requests()).unwrap().is_empty(),
            "nothing is sent while off"
        );

        enabled.store(true, Ordering::SeqCst);
        assert!(
            rt.block_on(server.received_requests()).unwrap().is_empty(),
            "opting in sends nothing by itself"
        );
        assert!(core.track("app_started".into(), &[]));
        assert!(core.flush(Duration::from_secs(5)));

        let events: Vec<Value> = rt
            .block_on(server.received_requests())
            .unwrap()
            .iter()
            .map(|request| serde_json::from_slice::<Value>(&request.body).unwrap())
            .collect();
        assert_eq!(events.len(), 1, "{events:#?}");
        assert_eq!(events[0]["event"], "app_started");
        for event in &events {
            let name = event["event"].as_str().unwrap_or_default();
            assert!(!name.starts_with("onboarding_step_"), "{event}");
            assert_ne!(name, "$set", "{event}");
            assert!(event["properties"].get("$set").is_none(), "{event}");
        }
    }

    /// Crashes, operational errors and reports go through the same allow-list. Secrets planted
    /// in every field a caller can reach never appear in what is sent.
    #[test]
    fn seeded_secrets_never_leave_through_the_error_and_crash_paths() {
        let rt = runtime();
        let server = rt.block_on(MockServer::start());
        rt.block_on(async {
            Mock::given(method("POST"))
                .and(path("/i/v0/e/"))
                .respond_with(ResponseTemplate::new(200))
                .mount(&server)
                .await;
        });
        let client = AnalyticsClientBuilder::default()
            .with_posthog_endpoint("phc_test", server.uri())
            .build();
        let core = AnalyticsCore::new(
            client,
            rt.handle().clone(),
            None,
            None,
            Box::new(|| false),
            Box::new(|| true),
        );
        use super::super::errors::{crash_properties, operational_error_properties};
        // check-clean:allow-start made-up values planted to prove none is ever sent
        let secrets = [
            "jane.doe@example.com",
            "/Users/janedoe/Library/Application Support/Takeaway",
            "sk-ant-api03-Zq9fJ3kLmN0pQrStUvWxYz0123456789abcdef",
            "0b9c7a52-3d1e-4f6a-9b8c-7d6e5f4a3b2c",
            "https://example.com/private?token=abc",
        ];
        // check-clean:allow-end
        for secret in secrets {
            // A crash location, an operation's stage, provider and status, each holding a secret.
            core.deliver("app_crash".into(), &crash_properties(secret));
            core.deliver(
                "operational_error".into(),
                &operational_error_properties("upload", Some(secret), Some(secret), Some(500)),
            );
            // Fields no error event lists.
            core.deliver(
                "operational_error".into(),
                &[
                    ("operation", json!("upload")),
                    ("message", json!(secret)),
                    ("error", json!(secret)),
                ],
            );
        }
        // A clean crash does go out, so the check above is not vacuous.
        core.deliver("app_crash".into(), &crash_properties("capture.rs:5980"));
        assert!(core.flush(Duration::from_secs(5)));
        let requests = rt.block_on(server.received_requests()).unwrap();
        let sent: Vec<String> = requests
            .iter()
            .map(|request| String::from_utf8_lossy(&request.body).into_owned())
            .collect();
        for body in &sent {
            for secret in secrets {
                assert!(!body.contains(secret), "{secret} left in {body}");
            }
        }
        assert!(sent.iter().any(|body| body.contains("capture.rs:5980")));
    }

    #[test]
    fn crashes_and_failed_steps_appear_as_exception_events_with_only_approved_fields() {
        let rt = runtime();
        let server = rt.block_on(MockServer::start());
        rt.block_on(async {
            Mock::given(method("POST"))
                .and(path("/i/v0/e/"))
                .respond_with(ResponseTemplate::new(200))
                .mount(&server)
                .await;
        });
        let client = AnalyticsClientBuilder::default()
            .with_posthog_endpoint("phc_test", server.uri())
            .build();
        let core = AnalyticsCore::new(
            client,
            rt.handle().clone(),
            None,
            None,
            Box::new(|| false),
            Box::new(|| true),
        );
        use super::super::errors::{crash_properties, operational_error_properties};
        core.deliver("app_crash".into(), &crash_properties("capture.rs:5980"));
        core.deliver(
            "operational_error".into(),
            &operational_error_properties("upload", Some("transcode"), Some("takeaway"), Some(502)),
        );
        // Even if a caller tried to attach error text, only allow-listed fields leave.
        core.deliver(
            "operational_error".into(),
            &[
                ("operation", json!("upload")),
                ("message", json!("private panic text")),
                ("error", json!("private error text")),
            ],
        );
        assert!(core.flush(Duration::from_secs(5)));
        let mut bodies: Vec<Value> = rt
            .block_on(server.received_requests())
            .unwrap()
            .iter()
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .collect();
        assert_eq!(bodies.len(), 3, "{bodies:#?}");
        // The three requests are sent at once and may arrive in any order: the crash first, then
        // the failed step with a stage, then the one without.
        bodies.sort_by_key(|body| {
            (
                body["properties"]["$exception_list"][0]["type"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                body["properties"].get("stage").is_none(),
            )
        });
        for body in &bodies {
            assert_eq!(body["event"], "$exception", "{body}");
            assert!(body["properties"].get("message").is_none(), "{body}");
            assert!(body["properties"].get("error").is_none(), "{body}");
            assert!(!body.to_string().contains("private"), "{body}");
            let list = body["properties"]["$exception_list"].as_array().unwrap();
            assert_eq!(list.len(), 1, "{body}");
            assert!(list[0]["type"].is_string(), "{body}");
            assert!(list[0]["value"].is_string(), "{body}");
        }
        assert_eq!(
            bodies[0]["properties"]["$exception_list"],
            json!([{ "type": "app_crash", "value": "capture.rs:5980" }])
        );
        assert_eq!(
            bodies[1]["properties"]["$exception_list"],
            json!([{ "type": "operational_error", "value": "upload" }])
        );
        assert_eq!(bodies[1]["properties"]["operation"], "upload");
        assert_eq!(bodies[1]["properties"]["stage"], "transcode");
        assert_eq!(bodies[1]["properties"]["provider"], "takeaway");
        assert_eq!(bodies[1]["properties"]["status_code"], 502);
        assert_eq!(
            bodies[2]["properties"]["$exception_list"],
            json!([{ "type": "operational_error", "value": "upload" }])
        );
        assert!(bodies[2]["properties"].get("stage").is_none());
    }

    #[test]
    fn error_events_carry_no_person_fields_when_only_error_reports_are_on() {
        let rt = runtime();
        let server = rt.block_on(MockServer::start());
        rt.block_on(async {
            Mock::given(method("POST"))
                .and(path("/i/v0/e/"))
                .respond_with(ResponseTemplate::new(200))
                .mount(&server)
                .await;
        });
        let client = AnalyticsClientBuilder::default()
            .with_posthog_endpoint("phc_test", server.uri())
            .build();
        let core = AnalyticsCore::new(
            client,
            rt.handle().clone(),
            None,
            None,
            Box::new(|| false),
            Box::new(|| true),
        );
        let snapshot = crate::product::settings::decode(&[
            json!({
                "id": "spoken_languages",
                "value_json": json!(["en", "fr"]).to_string(),
                "oversized": 0,
                "source_rank": 0,
            }),
            json!({
                "id": "current_llm_provider",
                "value_json": "\"anthropic\"",
                "oversized": 0,
                "source_rank": 0,
            }),
            json!({
                "id": "current_llm_model",
                "value_json": "\"~anthropic/claude-sonnet-latest\"",
                "oversized": 0,
                "source_rank": 0,
            }),
            json!({
                "id": "current_stt_provider",
                "value_json": "\"deepgram\"",
                "oversized": 0,
                "source_rank": 0,
            }),
            json!({
                "id": "current_stt_model",
                "value_json": "\"nova-3-general\"",
                "oversized": 0,
                "source_rank": 0,
            }),
        ])
        .unwrap();
        assert!(core.sync_settings_properties(&snapshot));
        assert!(core.set_plan("trial", Some(chrono::Utc::now().timestamp() + 5 * 86_400)));
        assert!(core.set_properties(
            Map::from_iter([("has_configured_ai".to_owned(), json!(true))]),
            Map::new(),
        ));
        use super::super::errors::{crash_properties, operational_error_properties};
        assert!(core.deliver("app_crash".into(), &crash_properties("capture.rs:5980")));
        assert!(core.deliver(
            "operational_error".into(),
            &operational_error_properties("upload", Some("transcode"), Some("takeaway"), Some(502)),
        ));
        assert!(core.flush(Duration::from_secs(5)));
        let bodies: Vec<Value> = rt
            .block_on(server.received_requests())
            .unwrap()
            .iter()
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .collect();
        assert_eq!(bodies.len(), 2, "{bodies:#?}");
        for body in &bodies {
            assert_eq!(body["event"], "$exception", "{body}");
            let properties = body["properties"].as_object().unwrap();
            assert_eq!(properties["$process_person_profile"], json!(false));
            assert_eq!(properties["$geoip_disable"], json!(true));
            for forbidden in [
                "plan",
                "trial",
                "spoken_languages",
                "current_llm_provider",
                "current_llm_model",
                "current_stt_provider",
                "current_stt_model",
                "has_configured_ai",
                "is_signed_up",
                "platform",
                "$session_id",
                "surface",
                "app_shell",
                "analytics_schema_version",
                "$set",
                "$set_once",
            ] {
                assert!(
                    !properties.contains_key(forbidden),
                    "error event carried usage field {forbidden}: {body}"
                );
            }
            for required in [
                "app_version",
                "os_version",
                "arch",
                "app_identifier",
                "bundle_id",
                "git_hash",
            ] {
                assert!(
                    properties.contains_key(required),
                    "error event missing {required}: {body}"
                );
            }
        }
    }

    #[test]
    fn deliver_checks_usage_and_error_consent_for_each_event_kind() {
        let rt = runtime();
        let usage_off_server = rt.block_on(MockServer::start());
        let error_off_server = rt.block_on(MockServer::start());
        rt.block_on(async {
            for server in [&usage_off_server, &error_off_server] {
                Mock::given(method("POST"))
                    .and(path("/i/v0/e/"))
                    .respond_with(ResponseTemplate::new(200))
                    .mount(server)
                    .await;
            }
        });
        use super::super::errors::{crash_properties, operational_error_properties};

        // Usage off, error reports on: only the exception goes.
        let usage_off = AnalyticsCore::new(
            AnalyticsClientBuilder::default()
                .with_posthog_endpoint("phc_test", usage_off_server.uri())
                .build(),
            rt.handle().clone(),
            None,
            None,
            Box::new(|| false),
            Box::new(|| true),
        );
        assert!(
            !usage_off.deliver("app_started".into(), &[]),
            "deliver refuses usage while usage is off"
        );
        assert!(usage_off.deliver("app_crash".into(), &crash_properties("capture.rs:5980")));
        assert!(usage_off.flush(Duration::from_secs(5)));
        let bodies: Vec<Value> = rt
            .block_on(usage_off_server.received_requests())
            .unwrap()
            .iter()
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .collect();
        assert_eq!(bodies.len(), 1, "{bodies:#?}");
        assert_eq!(bodies[0]["event"], "$exception");

        // Usage on, error reports off: only the usage event goes.
        let error_off = AnalyticsCore::new(
            AnalyticsClientBuilder::default()
                .with_posthog_endpoint("phc_test", error_off_server.uri())
                .build(),
            rt.handle().clone(),
            None,
            None,
            Box::new(|| true),
            Box::new(|| false),
        );
        assert!(
            !error_off.deliver("app_crash".into(), &crash_properties("capture.rs:5980")),
            "deliver refuses a crash while error reports are off"
        );
        assert!(
            !error_off.deliver(
                "operational_error".into(),
                &operational_error_properties("upload", Some("transcode"), None, Some(502)),
            ),
            "deliver refuses a failed step while error reports are off"
        );
        assert!(error_off.deliver("app_started".into(), &[]));
        assert!(error_off.flush(Duration::from_secs(5)));
        let bodies: Vec<Value> = rt
            .block_on(error_off_server.received_requests())
            .unwrap()
            .iter()
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .collect();
        assert_eq!(bodies.len(), 1, "{bodies:#?}");
        assert_eq!(bodies[0]["event"], "app_started");
    }

    #[test]
    fn first_open_and_set_properties_deliver_and_flush_cleanly() {
        let rt = runtime();
        let server = rt.block_on(MockServer::start());
        rt.block_on(async {
            Mock::given(method("POST"))
                .and(path("/i/v0/e/"))
                .respond_with(ResponseTemplate::new(200))
                .mount(&server)
                .await;
        });

        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join(FIRST_OPENED_MARKER);
        let client = AnalyticsClientBuilder::default()
            .with_posthog_endpoint("phc_test", server.uri())
            .build();
        let core = AnalyticsCore::new(
            client,
            rt.handle().clone(),
            Some(marker.clone()),
            None,
            Box::new(|| true),
            Box::new(|| false),
        );

        assert!(core.track_first_open_if_needed());
        assert!(!core.track_first_open_if_needed());
        assert!(core.flush(Duration::from_secs(5)));
        assert!(marker.exists());

        let snapshot = crate::product::settings::decode(&[
            json!({
                "id": "current_stt_provider",
                "value_json": "\"takeaway\"",
                "oversized": 0,
                "source_rank": 0,
            }),
            json!({
                "id": "current_llm_model",
                "value_json": "\"~anthropic/claude-sonnet-latest\"",
                "oversized": 0,
                "source_rank": 0,
            }),
        ])
        .unwrap();
        assert!(core.sync_settings_properties(&snapshot));
        assert!(!core.sync_settings_properties(&snapshot));
        assert!(core.track("note_created".into(), &[]));
        assert!(core.flush(Duration::from_secs(5)));

        let apple_snapshot = crate::product::settings::decode(&[
            json!({
                "id": "current_stt_provider",
                "value_json": "\"takeaway\"",
                "oversized": 0,
                "source_rank": 0,
            }),
            json!({
                "id": "current_llm_model",
                "value_json": format!("{:?}", crate::product::provider_catalog::APPLE_FOUNDATION_MODEL),
                "oversized": 0,
                "source_rank": 0,
            }),
        ])
        .unwrap();
        assert!(core.sync_settings_properties(&apple_snapshot));
        assert!(core.track("note_edited".into(), &[]));
        assert!(core.flush(Duration::from_secs(5)));

        let requests = rt.block_on(server.received_requests()).unwrap();
        let bodies: Vec<Value> = requests
            .iter()
            .map(|req| serde_json::from_slice(&req.body).unwrap())
            .collect();
        let event_names: Vec<&str> = bodies
            .iter()
            .map(|body| body["event"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            event_names,
            ["app_first_opened", "note_created", "note_edited"]
        );
        for body in &bodies {
            assert_eq!(
                body["properties"]["$process_person_profile"], false,
                "{body}"
            );
            assert!(body["properties"].get("$set").is_none(), "{body}");
            assert!(body["properties"].get("$set_once").is_none(), "{body}");
            assert_eq!(
                body["properties"]["os_version"],
                takeaway_host::os_version()
            );
        }

        let first_open_body = &bodies[0];
        assert_eq!(
            first_open_body["properties"]["first_open_marker"],
            "local_install"
        );
        assert_eq!(first_open_body["properties"]["app_shell"], "gpui");
        assert_eq!(
            first_open_body["properties"]["bundle_id"],
            crate::platform::package::AppIds::current().app_user_model_id
        );
        assert!(first_open_body["properties"]["$session_id"].is_string());

        assert_eq!(bodies[1]["properties"]["current_stt_provider"], "takeaway");
        assert_eq!(
            bodies[1]["properties"]["current_llm_model"],
            "~anthropic/claude-sonnet-latest"
        );
        assert_eq!(
            bodies[2]["properties"]["current_llm_model"],
            crate::product::provider_catalog::APPLE_FOUNDATION_MODEL
        );
    }

    #[test]
    fn events_carry_approved_person_fields_without_person_profiles() {
        let rt = runtime();
        let server = rt.block_on(MockServer::start());
        rt.block_on(async {
            Mock::given(method("POST"))
                .and(path("/i/v0/e/"))
                .respond_with(ResponseTemplate::new(200))
                .mount(&server)
                .await;
        });
        let client = AnalyticsClientBuilder::default()
            .with_posthog_endpoint("phc_test", server.uri())
            .build();
        let core = AnalyticsCore::new(
            client,
            rt.handle().clone(),
            None,
            None,
            Box::new(|| true),
            Box::new(|| false),
        );
        let snapshot = crate::product::settings::decode(&[
            json!({
                "id": "spoken_languages",
                "value_json": json!(["en", "fr"]).to_string(),
                "oversized": 0,
                "source_rank": 0,
            }),
            json!({
                "id": "current_llm_provider",
                "value_json": "\"anthropic\"",
                "oversized": 0,
                "source_rank": 0,
            }),
            json!({
                "id": "current_llm_model",
                "value_json": "\"~anthropic/claude-sonnet-latest\"",
                "oversized": 0,
                "source_rank": 0,
            }),
            json!({
                "id": "current_stt_provider",
                "value_json": "\"deepgram\"",
                "oversized": 0,
                "source_rank": 0,
            }),
            json!({
                "id": "current_stt_model",
                "value_json": "\"nova-3-general\"",
                "oversized": 0,
                "source_rank": 0,
            }),
        ])
        .unwrap();
        assert!(core.sync_settings_properties(&snapshot));
        assert!(core.set_plan("trial", Some(chrono::Utc::now().timestamp() + 5 * 86_400)));
        assert!(core.set_properties(
            Map::from_iter([
                ("has_configured_ai".to_owned(), json!(true)),
                // check-clean:allow-start made-up address planted to prove it never leaves
                ("email".to_owned(), json!("person@example.com")),
                // check-clean:allow-end
                ("account_id".to_owned(), json!("acct-123")),
            ]),
            Map::from_iter([("channel".to_owned(), json!("stable"))]),
        ));
        assert!(core.track(
            "note_created".into(),
            &[
                ("$set", json!({"plan": "pro"})),
                // check-clean:allow-start made-up address planted to prove it never leaves
                ("$set_once", json!({"email": "person@example.com"})),
                // check-clean:allow-end
                ("has_event_id", json!(true)),
            ]
        ));
        assert!(core.flush(Duration::from_secs(5)));
        let requests = rt.block_on(server.received_requests()).unwrap();
        assert_eq!(requests.len(), 1);
        let raw = String::from_utf8_lossy(&requests[0].body).into_owned();
        let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
        let properties = body["properties"].as_object().unwrap();
        assert_eq!(body["event"], "note_created");
        assert_eq!(properties["$process_person_profile"], json!(false));
        assert!(!properties.contains_key("$set"), "{raw}");
        assert!(!properties.contains_key("$set_once"), "{raw}");
        assert!(!raw.contains("\"$set\""), "{raw}");
        // check-clean:allow-start made-up address planted to prove it never leaves
        assert!(!raw.contains("person@example.com"), "{raw}");
        // check-clean:allow-end
        assert!(!raw.contains("acct-123"), "{raw}");
        assert_eq!(properties["plan"], "trial");
        assert_eq!(properties["trial"], "4-7");
        assert_eq!(properties["is_signed_up"], true);
        assert_eq!(properties["has_configured_ai"], true);
        assert_eq!(properties["spoken_languages"], json!(["en", "fr"]));
        assert_eq!(properties["current_llm_provider"], "anthropic");
        assert_eq!(
            properties["current_llm_model"],
            "~anthropic/claude-sonnet-latest"
        );
        assert_eq!(properties["current_stt_provider"], "deepgram");
        assert_eq!(properties["current_stt_model"], "nova-3-general");
        assert_eq!(properties["os_version"], takeaway_host::os_version());
    }

    #[test]
    fn failed_first_open_can_retry_until_persisted() {
        let rt = runtime();
        let server = rt.block_on(MockServer::start());
        rt.block_on(async {
            Mock::given(method("POST"))
                .and(path("/i/v0/e/"))
                .respond_with(ResponseTemplate::new(500))
                .up_to_n_times(1)
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/i/v0/e/"))
                .respond_with(ResponseTemplate::new(200))
                .mount(&server)
                .await;
        });

        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join(FIRST_OPENED_MARKER);
        let client = AnalyticsClientBuilder::default()
            .with_posthog_endpoint("phc_test", server.uri())
            .build();
        let core = AnalyticsCore::new(
            client,
            rt.handle().clone(),
            Some(marker.clone()),
            None,
            Box::new(|| true),
            Box::new(|| false),
        );

        assert!(core.track_first_open_if_needed());
        assert!(core.flush(Duration::from_secs(5)));
        assert!(!marker.exists());

        assert!(core.track_first_open_if_needed());
        assert!(core.flush(Duration::from_secs(5)));
        assert!(marker.exists());
        assert!(!core.track_first_open_if_needed());
    }
}
