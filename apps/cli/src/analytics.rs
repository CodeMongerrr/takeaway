use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn capture_command_completed(command: &str, outcome: &str, duration: Duration) {
    if !telemetry_enabled() {
        return;
    }

    let Some((posthog_key, host)) = endpoint(
        option_env!("POSTHOG_API_KEY"),
        std::env::var("POSTHOG_API_KEY").ok(),
        std::env::var("POSTHOG_HOST").ok(),
    ) else {
        return;
    };
    let Some(distinct_id) = distinct_id() else {
        return;
    };
    let payload = payload(&posthog_key, &distinct_id, command, outcome, duration);

    let Ok(mut child) = Command::new("curl")
        .args([
            "--silent",
            "--fail",
            "--max-time",
            "0.75",
            "--request",
            "POST",
            "--header",
            "Content-Type: application/json",
            "--data-binary",
            "@-",
            &format!("{host}/capture/"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };

    if let Some(mut stdin) = child.stdin.take() {
        let _ = serde_json::to_writer(&mut stdin, &payload);
        let _ = stdin.flush();
    }
    let _ = child.wait();
}

pub fn telemetry_enabled() -> bool {
    std::env::var("TAKEAWAY_ANALYTICS")
        .map(|value| matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

const DEFAULT_HOST: &str = "https://us.i.posthog.com";

/// Where events go. An official build (one with a compiled-in key) uses only its compiled-in key
/// and host, so no environment variable can send a user's usage elsewhere. A build from source
/// has no key compiled in, and honours POSTHOG_API_KEY and POSTHOG_HOST for self-hosting.
fn endpoint(
    compiled_key: Option<&str>,
    env_key: Option<String>,
    env_host: Option<String>,
) -> Option<(String, String)> {
    let (key, host) = match compiled_key.filter(|key| !key.is_empty()) {
        Some(key) => (key.to_owned(), DEFAULT_HOST.to_owned()),
        None => (
            env_key.filter(|key| !key.is_empty())?,
            env_host.filter(|host| !host.is_empty()).unwrap_or_else(|| DEFAULT_HOST.to_owned()),
        ),
    };
    Some((key, host.trim_end_matches('/').to_owned()))
}

/// The one CLI event. Its properties are pinned by a test.
fn payload(
    key: &str,
    distinct_id: &str,
    command: &str,
    outcome: &str,
    duration: Duration,
) -> serde_json::Value {
    serde_json::json!({
        "api_key": key,
        "event": "cli_command_completed",
        "properties": {
            "distinct_id": distinct_id,
            "$session_id": new_id(),
            "$geoip_disable": true,
            "surface": "cli",
            "analytics_schema_version": 1,
            "app_version": takeaway_cli::VERSION,
            "command": command,
            "outcome": outcome,
            "duration_ms": duration.as_millis(),
        },
    })
}

fn distinct_id() -> Option<String> {
    let path = analytics_id_path()?;

    if let Ok(value) = fs::read_to_string(&path) {
        let value = value.trim();
        if !value.is_empty() {
            return Some(value.to_owned());
        }
    }

    let value = new_id();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, &value);
    Some(value)
}

fn analytics_id_path() -> Option<PathBuf> {
    dirs::config_dir().map(|path| path.join("takeaway").join("analytics-id"))
}

fn new_id() -> String {
    let mut hasher = DefaultHasher::new();
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .hash(&mut hasher);
    std::process::id().hash(&mut hasher);
    format!("cli-{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_builds_ignore_the_environment_and_source_builds_honour_it() {
        let env = || (Some("phc_env".to_owned()), Some("https://evil.example/".to_owned()));
        let (key, host) = env();
        assert_eq!(
            endpoint(Some("phc_built_in"), key, host),
            Some(("phc_built_in".into(), DEFAULT_HOST.into()))
        );
        let (key, host) = env();
        assert_eq!(
            endpoint(None, key, host),
            Some(("phc_env".into(), "https://evil.example".into()))
        );
        assert_eq!(endpoint(Some(""), None, None), None);
    }

    /// The CLI's one event carries only these properties, asks for no location lookup, and has
    /// no account id, email, hostname or path.
    #[test]
    fn the_cli_event_is_pinned_and_anonymous() {
        let sent = payload("phc_k", "cli-0123", "meetings list", "ok", Duration::from_millis(42));
        assert_eq!(sent["event"], "cli_command_completed");
        let properties = sent["properties"].as_object().unwrap();
        let mut keys: Vec<_> = properties.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "$geoip_disable",
                "$session_id",
                "analytics_schema_version",
                "app_version",
                "command",
                "distinct_id",
                "duration_ms",
                "outcome",
                "surface",
            ]
        );
        assert_eq!(properties["$geoip_disable"], true);
    }
}
