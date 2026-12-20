mod analytics;
mod sentry;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};
use takeaway_desktop_identity::Channel;

use crate::product::settings::{self, Snapshot};

static CRASH_REPORTING_ENABLED: AtomicBool = AtomicBool::new(false);
static TELEMETRY_ENABLED: AtomicBool = AtomicBool::new(false);
/// Consents turned off in this session, held until they are turned on again.
static TELEMETRY_REVOKED: AtomicBool = AtomicBool::new(false);
static CRASH_REPORTING_REVOKED: AtomicBool = AtomicBool::new(false);
/// Dev, staging and nightly builds send error reports without asking. Stable builds ask.
static CHANNEL: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

pub fn set_telemetry_enabled(enabled: bool) {
    TELEMETRY_ENABLED.store(enabled, Ordering::SeqCst);
    if enabled {
        analytics::sync_plan();
        analytics::sync_settings_properties_if_pending();
    }
}

pub fn set_crash_reporting_enabled(enabled: bool) {
    CRASH_REPORTING_ENABLED.store(enabled, Ordering::SeqCst);
}

/// Called as a consent setting is written. Turning a consent off applies at once, before the
/// settings watch reports the write, and holds until the consent is turned on again, so neither
/// a snapshot read earlier nor a failed write can turn it back on. Usage data and error reports
/// are separate opt-ins, both off until the person turns them on.
pub fn consent_saving(key: &str, value: &Value) {
    let Some(enabled) = value.as_bool() else {
        return;
    };
    match key {
        "telemetry_consent" => {
            TELEMETRY_REVOKED.store(!enabled, Ordering::SeqCst);
            if !enabled {
                set_telemetry_enabled(false);
            }
        }
        "crash_reporting_consent" => {
            CRASH_REPORTING_REVOKED.store(!enabled, Ordering::SeqCst);
            if !enabled {
                set_crash_reporting_enabled(false);
            }
        }
        _ => {}
    }
}

/// Applies the consent a settings snapshot stores, keeping revocations made in this session.
pub fn apply_consent(snapshot: &Snapshot) {
    let (telemetry, crash) = consent_from_settings(snapshot);
    set_telemetry_enabled(telemetry && !TELEMETRY_REVOKED.load(Ordering::SeqCst));
    set_crash_reporting_enabled(crash && !CRASH_REPORTING_REVOKED.load(Ordering::SeqCst));
}

/// Serializes tests that flip the process-wide consent flags or the global Sentry client, and
/// clears revocations an earlier test left behind.
#[cfg(test)]
fn consent_test_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let guard = LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
    TELEMETRY_REVOKED.store(false, Ordering::SeqCst);
    CRASH_REPORTING_REVOKED.store(false, Ordering::SeqCst);
    guard
}

/// Both consents are off until chosen; tests of opting out turn one on first.
#[cfg(test)]
async fn opt_in(settings: &desktop_runtime::RuntimeHandle, key: &str) {
    let watch = crate::product::settings::watch(settings)
        .unwrap()
        .receive()
        .await
        .unwrap();
    let rows = watch.snapshots.borrow().rows.clone();
    let off = crate::product::settings::decode(&rows).unwrap()[key].clone();
    watch.unsubscribe().await.unwrap();
    crate::product::settings::save(settings, key.to_owned(), off, serde_json::json!(true))
        .unwrap()
        .receive()
        .await
        .unwrap();
}

pub fn telemetry_enabled() -> bool {
    TELEMETRY_ENABLED.load(Ordering::SeqCst)
}

pub fn crash_reporting_enabled() -> bool {
    CRASH_REPORTING_ENABLED.load(Ordering::SeqCst)
}

/// Whether error reports go out without asking: only when the person opted in, on every
/// channel. Test builds used to send regardless of the tick box.
pub fn error_reports_on() -> bool {
    crash_reporting_enabled()
}

/// A crash kept while error reports were off. Taking it removes it, so the person is asked once.
pub struct PendingCrash(::sentry::protocol::Event<'static>);

pub fn take_pending_crash() -> Option<PendingCrash> {
    sentry::take_pending_crash().map(PendingCrash)
}

/// Sends that one crash, which was sanitized before it was kept.
pub fn send_crash(crash: PendingCrash) {
    sentry::send_anyway(crash.0, None);
}

/// "Always send" on the crash prompt: turns error reports on, the way Settings → Privacy does.
pub async fn always_send_error_reports(runtime: &desktop_runtime::RuntimeHandle) {
    let key = "crash_reporting_consent";
    let result = async {
        let watch = settings::watch(runtime)?.receive().await?;
        let rows = watch.snapshots.borrow().rows.clone();
        let _ = watch.unsubscribe().await;
        let base = settings::decode(&rows)?[key].clone();
        consent_saving(key, &json!(true));
        settings::save(runtime, key.to_owned(), base, json!(true))?
            .receive()
            .await
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(%error, "could not turn on error reports");
    }
}

/// Whether this build can send a report at all. Builds without a reporting address can't.
pub fn can_send_reports() -> bool {
    sentry::can_send()
}

/// Whether this build can send usage data at all. Builds without a PostHog key can't.
pub fn can_share_usage() -> bool {
    analytics::posthog_key().is_some()
}

pub const SUPPORT_EMAIL: &str = "support@takeaway.theconveniencestore.ai";

/// The app and system lines a report or support email carries.
fn build_details() -> String {
    format!(
        "Takeaway {}, {} build\n{} {}, {}\n",
        crate::platform::package::VERSION,
        CHANNEL.get().copied().unwrap_or("local"),
        match std::env::consts::OS {
            "macos" => "macOS",
            "windows" => "Windows",
            "linux" => "Linux",
            other => other,
        },
        takeaway_host::os_version(),
        std::env::consts::ARCH,
    )
}

/// A support email with the person's words and the app and system, for builds that can't
/// send reports. The log stays out, as a mail link can't carry it.
pub fn support_mailto(note: &str) -> String {
    // mailto takes %20 for a space, never +.
    let encode = |text: &str| {
        url::form_urlencoded::byte_serialize(text.as_bytes())
            .collect::<String>()
            .replace('+', "%20")
    };
    let body = format!("{}\n\n{}", note.trim(), build_details());
    format!(
        "mailto:{SUPPORT_EMAIL}?subject={}&body={}",
        encode("Takeaway support"),
        encode(&body)
    )
}

/// Exactly what "Report a problem" sends: the person's words, the app and system, and the
/// recent log with emails, addresses, IDs and secrets removed.
pub fn problem_report(note: &str) -> String {
    let mut report = String::new();
    let note = note.trim();
    if !note.is_empty() {
        report.push_str(note);
        report.push_str("\n\n");
    }
    report.push_str(&build_details());
    let log = sentry::recent_log();
    if !log.is_empty() {
        report.push_str("\nRecent log\n");
        for line in log {
            report.push_str(&line);
            report.push('\n');
        }
    }
    report
}

/// Sends the report the person previewed. False when this build can't send reports.
pub fn send_problem_report(report: String) -> bool {
    if !can_send_reports() {
        return false;
    }
    let event = ::sentry::protocol::Event {
        message: Some("problem_report".into()),
        level: ::sentry::Level::Info,
        ..Default::default()
    };
    let attachment = ::sentry::protocol::Attachment {
        buffer: report.into_bytes(),
        filename: "report.txt".into(),
        content_type: Some("text/plain".into()),
        ty: None,
    };
    sentry::send_anyway(event, Some(attachment));
    true
}

pub fn consent_from_settings(snapshot: &Snapshot) -> (bool, bool) {
    let telemetry = snapshot
        .get("telemetry_consent")
        .and_then(|setting| setting.value.as_bool())
        .unwrap_or(false);
    let crash = snapshot
        .get("crash_reporting_consent")
        .and_then(|setting| setting.value.as_bool())
        .unwrap_or(false);
    (telemetry, crash)
}

/// Reads managed settings (fail-closed on any validation/read error) and existing local
/// SQLite consent flags before `init_sentry` / `init_analytics`, without modifying or creating DB files.
pub fn load_startup_consent(database: &Path) -> (bool, bool) {
    let managed = match database
        .parent()
        .map(|dir| takeaway_db_app::read_managed_settings(&dir.join("managed_settings.json")))
    {
        Some(Ok(settings)) => settings,
        Some(Err(error)) => {
            tracing::warn!(%error, "failing closed: unreadable or invalid managed_settings.json");
            return (false, false);
        }
        None => return (false, false),
    };

    let mut rows = if database.is_file() {
        let Some(rows) = read_database_consent_rows(database) else {
            return (false, false);
        };
        rows
    } else {
        Vec::new()
    };

    for key in ["telemetry_consent", "crash_reporting_consent"] {
        if let Some(value) = managed.get(key) {
            rows.retain(|row| row["id"] != key);
            rows.push(json!({
                "id": key,
                "value_json": value.to_string(),
                "oversized": 0,
                "source_rank": 0,
            }));
        }
    }

    if !consent_rows_valid(&rows) {
        return (false, false);
    }

    settings::decode(&rows)
        .map(|snapshot| consent_from_settings(&snapshot))
        .unwrap_or((false, false))
}

fn consent_rows_valid(rows: &[Value]) -> bool {
    for row in rows {
        let Some(id) = row["id"].as_str() else {
            return false;
        };
        let Some(value_json) = row["value_json"].as_str() else {
            return false;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(value_json) else {
            return false;
        };
        match id {
            "telemetry_consent" | "crash_reporting_consent" if !parsed.is_boolean() => {
                return false;
            }
            _ => {}
        }
    }
    true
}

fn read_database_consent_rows(database: &Path) -> Option<Vec<Value>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    runtime.block_on(async move {
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(database)
            .read_only(true);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .ok()?;
        let table_exists: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'app_settings'",
        )
        .fetch_optional(&pool)
        .await
        .ok()?;
        if table_exists.is_none() {
            return Some(Vec::new());
        }
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, value_json FROM app_settings WHERE id IN ('telemetry_consent', 'crash_reporting_consent')",
        )
        .fetch_all(&pool)
        .await
        .ok()?;
        Some(
            rows.into_iter()
                .map(|(id, value_json)| {
                    json!({
                        "id": id,
                        "value_json": value_json,
                        "oversized": 0,
                        "source_rank": 0,
                    })
                })
                .collect(),
        )
    })
}

/// `data_dir` holds a crash kept while error reports are off, until the next launch asks.
pub fn init_sentry(
    channel: Option<Channel>,
    data_dir: Option<&Path>,
) -> Option<::sentry::ClientInitGuard> {
    let _ = CHANNEL.set(channel.map_or("local", Channel::name));
    sentry::init(channel, data_dir)
}

pub fn init_analytics(channel: Option<Channel>, root: &Path) {
    analytics::init(channel, root);
}

pub fn sentry_tracing_layer<S>() -> impl tracing_subscriber::Layer<S>
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    sentry::tracing_layer()
}

pub fn redacting_stderr() -> sentry::RedactingStderr {
    sentry::redacting_stderr()
}

pub fn capture_operational_error(
    operation: &'static str,
    stage: Option<&'static str>,
    error: &str,
    provider: Option<&str>,
    status_code: Option<u16>,
) {
    sentry::capture_operational_error(operation, stage, error, provider, status_code);
}

pub fn track(event: impl Into<String>, props: &[(&str, Value)]) {
    analytics::track(event, props);
}

pub fn set_properties(set: Map<String, Value>, set_once: Map<String, Value>) {
    analytics::set_properties(set, set_once);
}

/// The signed-in plan and how far into a trial, as anonymous person properties. No account id,
/// email or date is sent (owner, 18 Dec: "Keep usage events anonymous, with no account ID
/// attached").
pub fn set_plan(plan: &str, trial_ends_at: Option<i64>) {
    analytics::set_plan(plan, trial_ends_at);
}

pub fn sync_settings_properties(snapshot: &Snapshot) {
    analytics::sync_settings_properties(snapshot);
}

pub fn track_first_open_if_needed() {
    analytics::track_first_open_if_needed();
}

/// Signed out: usage continues under a new random install id.
pub fn clear_plan() {
    #[cfg(test)]
    CLEAR_PLAN_CALLS.with(|calls| calls.set(calls.get() + 1));
    analytics::clear_plan();
}

#[cfg(test)]
thread_local! {
    /// Resets of the usage id on this thread, for tests of the paths that must reset it.
    pub(crate) static CLEAR_PLAN_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn flush(timeout: Duration) -> bool {
    analytics::flush(timeout)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn row(id: &str, value_json: &str) -> Value {
        json!({
            "id": id,
            "value_json": value_json,
            "oversized": 0,
            "source_rank": 0,
        })
    }

    #[test]
    fn the_support_email_carries_the_note_and_this_build() {
        let link = support_mailto("  It froze.\nTwice + more  ");
        assert!(!link.contains([' ', '\n', '+']), "{link}");
        let url = url::Url::parse(&link).unwrap();
        assert_eq!(url.scheme(), "mailto");
        assert_eq!(url.path(), SUPPORT_EMAIL);
        let pairs: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(pairs["subject"], "Takeaway support");
        assert_eq!(
            pairs["body"],
            format!("It froze.\nTwice + more\n\n{}", build_details())
        );
        assert!(build_details().contains(crate::platform::package::VERSION));
    }

    #[test]
    fn consent_is_off_until_each_setting_is_stored_on() {
        let defaults = crate::product::settings::decode(&[]).unwrap();
        assert_eq!(consent_from_settings(&defaults), (false, false));

        let split =
            crate::product::settings::decode(&[row("crash_reporting_consent", "true")]).unwrap();
        assert_eq!(consent_from_settings(&split), (false, true));

        let both = crate::product::settings::decode(&[
            row("telemetry_consent", "true"),
            row("crash_reporting_consent", "false"),
        ])
        .unwrap();
        assert_eq!(consent_from_settings(&both), (true, false));
    }

    #[test]
    fn a_snapshot_read_before_an_opt_out_is_stored_does_not_undo_it() {
        let _consent = consent_test_guard();
        let earlier = crate::product::settings::decode(&[
            row("telemetry_consent", "true"),
            row("crash_reporting_consent", "true"),
        ])
        .unwrap();
        let stored_off = crate::product::settings::decode(&[
            row("telemetry_consent", "false"),
            row("crash_reporting_consent", "true"),
        ])
        .unwrap();
        apply_consent(&earlier);
        assert!(telemetry_enabled() && crash_reporting_enabled());

        consent_saving("telemetry_consent", &json!(false));
        apply_consent(&earlier);
        assert!(!telemetry_enabled() && crash_reporting_enabled());
        apply_consent(&stored_off);
        assert!(!telemetry_enabled() && crash_reporting_enabled());

        consent_saving("telemetry_consent", &json!(true));
        apply_consent(&earlier);
        assert!(telemetry_enabled() && crash_reporting_enabled());

        consent_saving("crash_reporting_consent", &json!(false));
        apply_consent(&earlier);
        assert!(telemetry_enabled() && !crash_reporting_enabled());
        consent_saving("crash_reporting_consent", &json!(true));
        apply_consent(&earlier);
        assert!(crash_reporting_enabled());
    }

    #[test]
    fn a_failed_opt_out_holds_after_an_earlier_off_snapshot() {
        let _consent = consent_test_guard();
        let stored_on =
            crate::product::settings::decode(&[row("telemetry_consent", "true")]).unwrap();
        let stored_off =
            crate::product::settings::decode(&[row("telemetry_consent", "false")]).unwrap();
        consent_saving("telemetry_consent", &json!(true));
        apply_consent(&stored_on);
        assert!(telemetry_enabled());

        consent_saving("telemetry_consent", &json!(false));
        apply_consent(&stored_off);
        apply_consent(&stored_on);
        assert!(!telemetry_enabled() && !crash_reporting_enabled());
    }

    #[test]
    fn turning_usage_data_off_keeps_error_reports_their_own_consent_allows() {
        let _consent = consent_test_guard();
        let crash_allowed =
            crate::product::settings::decode(&[row("crash_reporting_consent", "true")]).unwrap();
        apply_consent(&crash_allowed);
        consent_saving("telemetry_consent", &json!(false));
        assert!(!telemetry_enabled() && crash_reporting_enabled());
        apply_consent(&crash_allowed);
        assert!(!telemetry_enabled() && crash_reporting_enabled());
    }

    #[test]
    fn startup_consent_reads_database_and_fails_closed_on_managed_settings() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("app.db");
        assert_eq!(load_startup_consent(&db_path), (false, false));

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let pool = rt.block_on(async {
            let options = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&db_path)
                .create_if_missing(true);
            let pool = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(options)
                .await
                .unwrap();
            sqlx::query("CREATE TABLE app_settings (id TEXT PRIMARY KEY, value_json TEXT NOT NULL)")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT OR REPLACE INTO app_settings (id, value_json) VALUES ('telemetry_consent', 'false'), ('crash_reporting_consent', 'true')",
            )
            .execute(&pool)
            .await
            .unwrap();
            pool
        });
        assert_eq!(load_startup_consent(&db_path), (false, true));

        std::fs::write(
            dir.path().join("managed_settings.json"),
            br#"{"schema_version":1,"settings":{"telemetry_consent":false,"crash_reporting_consent":false}}"#,
        )
        .unwrap();
        assert_eq!(load_startup_consent(&db_path), (false, false));

        rt.block_on(async {
            sqlx::query(
                "INSERT OR REPLACE INTO app_settings (id, value_json) VALUES ('telemetry_consent', 'true'), ('crash_reporting_consent', 'true')",
            )
            .execute(&pool)
            .await
            .unwrap();
        });
        assert_eq!(load_startup_consent(&db_path), (false, false));

        std::fs::write(dir.path().join("managed_settings.json"), b"not-json").unwrap();
        assert_eq!(load_startup_consent(&db_path), (false, false));

        std::fs::remove_file(dir.path().join("managed_settings.json")).unwrap();
        rt.block_on(async {
            sqlx::query(
                "INSERT OR REPLACE INTO app_settings (id, value_json) VALUES ('telemetry_consent', '\"invalid\"')",
            )
            .execute(&pool)
            .await
            .unwrap();
        });
        assert_eq!(load_startup_consent(&db_path), (false, false));
    }
}

#[cfg(test)]
mod allow_list_tests {
    /// Every event the app tracks, and every literal property key it passes, is on the
    /// allow-list. An unlisted event would be dropped silently at the sink, so a new event must
    /// be added to the list (and so to the owner-reviewed event list) to be sent at all.
    #[test]
    fn every_tracked_event_and_key_is_on_the_allow_list() {
        let listed = |event: &str| {
            takeaway_analytics::EVENTS
                .iter()
                .find(|(name, _)| *name == event)
                .map(|(_, keys)| *keys)
        };
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![source];
        let mut checked = 0;
        while let Some(path) = files.pop() {
            if path.is_dir() {
                files.extend(
                    std::fs::read_dir(&path)
                        .unwrap()
                        .map(|entry| entry.unwrap().path()),
                );
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for (start, _) in text.match_indices("telemetry::track(") {
                let call = &text[start + "telemetry::track(".len()..];
                let call = &call[..call.find(");").unwrap_or(call.len()).min(1500)];
                let Some(name) = call
                    .trim_start()
                    .strip_prefix('"')
                    .and_then(|rest| rest.split('"').next())
                    // Skips this test's own search string, which is followed by `")`.
                    .filter(|name| name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
                else {
                    continue;
                };
                let keys = listed(name).unwrap_or_else(|| {
                    panic!("{name} in {} is not on the allow-list", path.display())
                });
                // A key opens a `("key", value)` pair; `json!("value")` is a value, not a key.
                for (at, _) in call
                    .match_indices("(\"")
                    .filter(|(at, _)| !call[..*at].ends_with('!'))
                {
                    let key = call[at + 2..].split('"').next().unwrap();
                    assert!(
                        keys.contains(&key),
                        "{name}.{key} in {} is not on the allow-list",
                        path.display()
                    );
                }
                checked += 1;
            }
        }
        assert!(checked > 50, "only {checked} track calls were found");
        // The two built from variables.
        for step in [
            "onboarding_step_viewed",
            "onboarding_step_completed",
            "onboarding_step_skipped",
        ] {
            assert_eq!(listed(step), Some(&["step", "platform"][..]));
        }
        assert_eq!(listed("settings_changed").map(<[_]>::len), Some(12));
    }
}
