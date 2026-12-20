//! Error and crash reports. Errors and crashes go out as allow-listed PostHog events, never as
//! free text: a crash is its source file and line, an error is its operation and stage. The one
//! exception is "Report a problem", which sends the redacted text the person previewed.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};

use regex::Regex;
use serde_json::{Value, json};
use takeaway_desktop_identity::Channel;
use tracing_subscriber::fmt::MakeWriter;

static EMAIL_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}").expect("valid regex")
});
static IP_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:\d{1,3}\.){3}\d{1,3}\b").expect("valid regex"));
static IPV6_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:[0-9a-fA-F]{1,4}:){2,7}[0-9a-fA-F]{1,4}\b").expect("valid regex")
});
static UUID_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b")
        .expect("valid regex")
});
static SECRET_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(bearer\s+|api[_ -]?key[=:]\s*|token[=:]\s*)[a-z0-9._~+/=-]{8,}")
        .expect("valid regex")
});

/// Where a crash waits while error reports are off, until the next launch asks about it.
static PENDING_CRASH: OnceLock<PathBuf> = OnceLock::new();
/// The last redacted log lines, for "Report a problem" to show before sending.
static RECENT_LOG: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
const RECENT_LOG_LINES: usize = 100;

fn looks_like_absolute_path(value: &str) -> bool {
    value.starts_with('/')
        || value.starts_with('\\')
        || matches!(value.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
}

fn safe_identifier(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()
        && value.len() <= 128
        && !looks_like_absolute_path(value)
        // A URL fits the characters below; module paths keep their "::".
        && !value.contains("://")
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_.:/-".contains(character)))
    .then_some(value)
}

fn redact_sensitive_text(value: &str, home_dir: Option<&str>) -> String {
    let mut redacted = value.to_string();
    if let Some(home) = home_dir {
        redacted = redacted.replace(home, "[HOME]");
    }
    redacted = EMAIL_REGEX
        .replace_all(&redacted, "[EMAIL_REDACTED]")
        .into_owned();
    redacted = IP_REGEX
        .replace_all(&redacted, "[IP_REDACTED]")
        .into_owned();
    redacted = IPV6_REGEX
        .replace_all(&redacted, "[IP_REDACTED]")
        .into_owned();
    redacted = UUID_REGEX
        .replace_all(&redacted, "[ID_REDACTED]")
        .into_owned();
    SECRET_REGEX
        .replace_all(&redacted, "$1[SECRET_REDACTED]")
        .into_owned()
}

fn basename_only(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .find(|segment| !segment.is_empty())
        .unwrap_or(path)
        .to_string()
}

/// Installs the crash hook. A crash is only its source file and line: the panic message can hold
/// anything the app was working on, so it is never read.
pub(super) fn init(channel: Option<Channel>, data_dir: Option<&Path>) {
    if channel.is_none() {
        return;
    }
    if let Some(dir) = data_dir {
        let _ = PENDING_CRASH.set(dir.join("pending-crash.json"));
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(location) = info.location() {
            keep_or_send_crash(&format!(
                "{}:{}",
                basename_only(location.file()),
                location.line()
            ));
        }
        previous(info);
    }));
}

/// With consent the crash goes now; otherwise it waits on disk for the next launch to ask.
fn keep_or_send_crash(location: &str) {
    if super::error_reports_on() {
        super::analytics::send("app_crash", &crash_properties(location));
        super::analytics::flush(std::time::Duration::from_millis(750));
    } else if let Some(path) = PENDING_CRASH.get() {
        let _ = std::fs::write(path, json!({ "location": location }).to_string());
    }
}

pub(super) fn crash_properties(location: &str) -> Vec<(&'static str, Value)> {
    vec![("location", json!(location))]
}

/// A crash kept while error reports were off. Taking it removes the file, so the person is asked once.
pub struct PendingCrash(String);

pub(super) fn take_pending_crash() -> Option<PendingCrash> {
    let path = PENDING_CRASH.get()?;
    let json = std::fs::read(path).ok()?;
    let _ = std::fs::remove_file(path);
    let location = serde_json::from_slice::<Value>(&json).ok()?["location"]
        .as_str()
        .and_then(safe_identifier)?
        .to_owned();
    Some(PendingCrash(location))
}

/// Sends the crash the person chose to send, even though error reports are off.
pub(super) fn send_crash(crash: PendingCrash) {
    super::analytics::send("app_crash", &crash_properties(&crash.0));
}

/// Sends the report the person previewed. False when this build can't send reports.
pub(super) fn send_problem_report(report: String) -> bool {
    can_send() && super::analytics::send("problem_report", &[("report", json!(report))])
}

pub(super) fn can_send() -> bool {
    super::analytics::can_send()
}

pub(super) fn capture_operational_error(
    operation: &'static str,
    stage: Option<&'static str>,
    error: &str,
    provider: Option<&str>,
    status_code: Option<u16>,
) {
    if !super::error_reports_on() || !is_reportable(error) {
        return;
    }
    super::analytics::send(
        "operational_error",
        &operational_error_properties(operation, stage, provider, status_code),
    );
}

/// A mistake of the person's own (a bad key, a quota) is not a bug of ours.
fn is_reportable(error: &str) -> bool {
    !takeaway_user_error::is_user_error_text(error)
        && !takeaway_user_error::is_ignored_error_text(error)
}

pub(super) fn operational_error_properties(
    operation: &'static str,
    stage: Option<&'static str>,
    provider: Option<&str>,
    status_code: Option<u16>,
) -> Vec<(&'static str, Value)> {
    let mut properties = vec![("operation", json!(operation))];
    if let Some(stage) = stage.and_then(safe_identifier) {
        properties.push(("stage", json!(stage)));
    }
    if let Some(provider) = provider.and_then(safe_identifier) {
        properties.push(("provider", json!(provider)));
    }
    if let Some(code) = status_code {
        properties.push(("status_code", json!(code)));
    }
    properties
}

pub(super) fn recent_log() -> Vec<String> {
    RECENT_LOG
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .cloned()
        .collect()
}

fn remember_log_line(line: &str) {
    let line = line.trim_end();
    if line.is_empty() {
        return;
    }
    let mut recent = RECENT_LOG.lock().unwrap_or_else(PoisonError::into_inner);
    if recent.len() == RECENT_LOG_LINES {
        recent.pop_front();
    }
    recent.push_back(line.to_owned());
}

pub struct RedactingWriter<W: Write> {
    inner: W,
    buffer: Vec<u8>,
    home_dir: Option<String>,
}

impl<W: Write> RedactingWriter<W> {
    pub fn new(inner: W) -> Self {
        Self::with_home_dir(
            inner,
            dirs::home_dir().map(|path| path.to_string_lossy().into_owned()),
        )
    }

    fn with_home_dir(inner: W, home_dir: Option<String>) -> Self {
        Self {
            inner,
            buffer: Vec::with_capacity(1024),
            home_dir,
        }
    }

    fn flush_buffer(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let line = String::from_utf8_lossy(&self.buffer);
        if !takeaway_user_error::is_user_error_text(&line) {
            let redacted = redact_sensitive_text(&line, self.home_dir.as_deref());
            remember_log_line(&redacted);
            self.inner.write_all(redacted.as_bytes())?;
        }
        self.buffer.clear();
        Ok(())
    }
}

impl<W: Write> Write for RedactingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        for &byte in buf {
            self.buffer.push(byte);
            if byte == b'\n' {
                self.flush_buffer()?;
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_buffer()?;
        self.inner.flush()
    }
}

impl<W: Write> Drop for RedactingWriter<W> {
    fn drop(&mut self) {
        let _ = self.flush_buffer();
    }
}

pub struct RedactingStderr;

impl<'a> MakeWriter<'a> for RedactingStderr {
    type Writer = RedactingWriter<io::StderrLock<'a>>;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter::new(io::stderr().lock())
    }
}

pub(super) fn redacting_stderr() -> RedactingStderr {
    RedactingStderr
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recent_log_keeps_the_last_redacted_lines() {
        let mut out = Vec::new();
        {
            let mut writer = RedactingWriter::with_home_dir(&mut out, None);
            for line in 0..RECENT_LOG_LINES + 5 {
                writeln!(writer, "WARN line {line} for bob@example.com").unwrap();
            }
        }
        let recent = recent_log();
        assert!(recent.len() <= RECENT_LOG_LINES);
        assert!(
            recent
                .iter()
                .any(|line| line.contains(&format!("line {}", RECENT_LOG_LINES + 4)))
        );
        assert!(recent.iter().all(|line| !line.contains("bob@example.com")));
    }

    #[test]
    fn redacting_writer_strips_pii_and_suppresses_user_errors() {
        let mut out = Vec::new();
        {
            let mut writer = RedactingWriter::with_home_dir(&mut out, Some("/Users/alice".into()));
            writeln!(
                writer,
                "WARN sync failed for alice@example.com at /Users/alice/notes/secret"
            )
            .unwrap();
            writeln!(writer, "ERROR insufficient_quota: please upgrade").unwrap();
            writer.flush().unwrap();
        }
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("[EMAIL_REDACTED]"));
        assert!(text.contains("[HOME]/notes/secret"));
        assert!(!text.contains("alice@example.com"));
        assert!(!text.contains("insufficient_quota"));
    }
}
