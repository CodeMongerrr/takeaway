use std::sync::Arc;
use std::time::Duration;

pub fn init() -> Option<sentry::ClientInitGuard> {
    if !crate::analytics::telemetry_enabled() {
        return None;
    }

    let dsn = dsn(
        crate::analytics::official_build(),
        option_env!("SENTRY_DSN"),
        std::env::var("SENTRY_DSN").ok(),
    )?;
    let guard = sentry::init(sentry::ClientOptions {
        dsn: dsn.parse().ok(),
        release: Some(format!("takeaway-cli@{}", takeaway_cli::VERSION).into()),
        environment: Some(if cfg!(debug_assertions) {
            "development".into()
        } else {
            "production".into()
        }),
        send_default_pii: false,
        attach_stacktrace: true,
        before_send: Some(Arc::new(|event| {
            takeaway_user_error::drop_user_error_event(event).map(scrub)
        })),
        ..Default::default()
    });
    sentry::configure_scope(|scope| {
        scope.set_tag("service.name", "cli");
        scope.set_tag("service.namespace", "takeaway");
        scope.set_tag("takeaway.surface", "cli");
    });
    Some(guard)
}

/// An official build uses only its compiled-in DSN, or sends nothing, so no environment variable
/// can send a user's crashes elsewhere. A build from source honours SENTRY_DSN for self-hosting.
fn dsn(official: bool, compiled: Option<&str>, env: Option<String>) -> Option<String> {
    match compiled.filter(|dsn| !dsn.is_empty()) {
        Some(dsn) => Some(dsn.to_owned()),
        None if official => None,
        None => env.filter(|dsn| !dsn.is_empty()),
    }
}

const TAGS: &[&str] = &[
    "service.name",
    "service.namespace",
    "takeaway.surface",
    "takeaway.operation",
    "takeaway.command",
    "error.code",
];
const MESSAGE: &str = "CLI command failed";

/// Keeps only what a report needs and can't identify anyone: the error type, function and module
/// names, the OS and runtime, and our own tags. The panic message, hostname, file paths, source
/// lines, breadcrumbs and anything else go, as the Mac app's reports already do.
fn scrub(mut event: sentry::protocol::Event<'static>) -> sentry::protocol::Event<'static> {
    event.server_name = None;
    event.user = None;
    event.request = None;
    event.breadcrumbs = Default::default();
    event.extra.clear();
    event.modules.clear();
    event.culprit = None;
    event.transaction = None;
    if event.message.as_deref() != Some(MESSAGE) {
        event.message = None;
    }
    event.logentry = None;
    event.tags.retain(|key, _| TAGS.contains(&key.as_str()));
    event
        .contexts
        .retain(|key, _| matches!(key.as_str(), "os" | "rust" | "runtime"));
    let frames = |stacktrace: &mut Option<sentry::protocol::Stacktrace>| {
        for frame in stacktrace
            .iter_mut()
            .flat_map(|trace| trace.frames.iter_mut())
        {
            frame.abs_path = None;
            frame.filename = None;
            frame.context_line = None;
            frame.pre_context.clear();
            frame.post_context.clear();
            frame.vars.clear();
        }
    };
    for exception in event.exception.values.iter_mut() {
        exception.value = None;
        frames(&mut exception.stacktrace);
        frames(&mut exception.raw_stacktrace);
    }
    for thread in event.threads.values.iter_mut() {
        thread.name = None;
        frames(&mut thread.stacktrace);
        frames(&mut thread.raw_stacktrace);
    }
    frames(&mut event.stacktrace);
    event
}

pub fn capture_command_error(command: &str, error_code: &str) {
    sentry::with_scope(
        |scope| {
            scope.set_tag("takeaway.operation", "cli_command");
            scope.set_tag("takeaway.command", command);
            scope.set_tag("error.code", error_code);
        },
        || {
            sentry::capture_message("CLI command failed", sentry::Level::Error);
        },
    );
}

pub fn flush() {
    if let Some(client) = sentry::Hub::current().client() {
        client.close(Some(Duration::from_millis(750)));
    }
}

#[cfg(test)]
mod tests {
    use sentry::protocol::{Context, Event, Exception, Frame, Stacktrace};

    use super::*;

    #[test]
    fn official_builds_ignore_sentry_dsn_and_source_builds_honour_it() {
        let env = || Some("https://key@evil.example/1".to_owned());
        assert_eq!(
            dsn(true, Some("https://key@ours/1"), env()).as_deref(),
            Some("https://key@ours/1")
        );
        assert_eq!(
            dsn(true, None, env()),
            None,
            "an official build with no DSN sends nothing"
        );
        assert_eq!(
            dsn(false, None, env()).as_deref(),
            Some("https://key@evil.example/1")
        );
        assert_eq!(dsn(false, Some(""), None), None);
    }

    #[test]
    fn a_crash_report_keeps_no_message_hostname_or_paths() {
        let mut event = Event {
            server_name: Some("janes-macbook.local".into()),
            message: Some("panicked at /Users/jane/notes/q4.md".into()),
            ..Default::default()
        };
        event
            .tags
            .insert("takeaway.command".into(), "meetings list".into());
        event.tags.insert("hostname".into(), "janes-macbook".into());
        event
            .extra
            .insert("arg".into(), "/Users/jane/secret".into());
        event
            .contexts
            .insert("device".into(), Context::Other(Default::default()));
        event
            .contexts
            .insert("os".into(), Context::Other(Default::default()));
        event.exception.values.push(Exception {
            ty: "panic".into(),
            value: Some("called unwrap on jane@example.com".into()),
            stacktrace: Some(Stacktrace {
                frames: vec![Frame {
                    function: Some("takeaway_cli::run".into()),
                    abs_path: Some("/Users/jane/src/takeaway/apps/cli/src/main.rs".into()),
                    filename: Some("main.rs".into()),
                    context_line: Some("let token = \"sk-secret\";".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        });
        let scrubbed = scrub(event);
        let json = serde_json::to_string(&scrubbed).unwrap();
        for secret in [
            "janes-macbook",
            "/Users/jane",
            "jane@example.com",
            "sk-secret",
            "q4.md",
            "main.rs",
        ] {
            assert!(!json.contains(secret), "{secret} in {json}");
        }
        assert_eq!(scrubbed.exception.values[0].ty, "panic");
        let frame = &scrubbed.exception.values[0]
            .stacktrace
            .as_ref()
            .unwrap()
            .frames[0];
        assert_eq!(frame.function.as_deref(), Some("takeaway_cli::run"));
        assert_eq!(
            scrubbed.tags.get("takeaway.command").map(String::as_str),
            Some("meetings list")
        );
        assert!(scrubbed.contexts.contains_key("os") && !scrubbed.contexts.contains_key("device"));
    }
}
