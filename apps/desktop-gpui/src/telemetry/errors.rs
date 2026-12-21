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
static SECRET_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(bearer\s+)[a-z0-9._~+/=-]{8,}").expect("valid regex"));
/// `access_token=…`, `refresh_token: …`, `api-key=…`, `client_secret=…`, `password=…`: any word
/// ending in one of these names, then `=` or `:`, then the value (quoted or not).
static KEYED_SECRET_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b([a-z0-9_-]*(?:token|api[_ -]?key|apikey|secret|password|passwd|key)\s*[=:]\s*)("[^"]*"|'[^']*'|[^\s"',;&]+)"#,
    )
    .expect("valid regex")
});
/// Provider keys such as `sk-…`, `sk-ant-…` and `sk-or-v1-…`.
static SK_KEY_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bsk-[A-Za-z0-9_-]{12,}").expect("valid regex"));
/// A JWT: three base64url parts, the first of which always starts `eyJ`.
static JWT_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\beyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]*").expect("valid regex")
});
/// A web address: the host stays, the user info, port, path and query go.
static URL_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b((?:https?|wss?|ftp)://)(?:[^\s/@"']*@)?([^\s/"'?#:)]+)(?::\d+)?[^\s"')]*"#)
        .expect("valid regex")
});
/// An absolute Unix path with at least one folder: the folders go, even ones with spaces in
/// their names, and the file name stays.
static UNIX_PATH_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(^|[\s"'(=:,\[])/(?:[^/"'\n]+/)+([^\s"')/]+)"#).expect("valid regex")
});
static WINDOWS_PATH_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\b[A-Za-z]:[\\/](?:[^\s"'\\/]+[\\/])*([^\s"'\\/]+)"#).expect("valid regex")
});
/// "Sarah's AirPods": a possessive name on a thing people name after themselves.
static OWNED_DEVICE_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b[\p{Lu}][\p{L}]+['\u{2019}]s\s+(?:AirPods(?:\s(?:Pro|Max))?|iPhone|iPad|MacBook(?:\s(?:Pro|Air))?|Mac(?:\s(?:mini|Studio|Pro))?|iMac|Apple\sWatch|Headphones|Headset|Speakers?|Mic(?:rophone)?|Beats\s?\w*|Galaxy\s?\w*|Pixel\s?\w*)",
    )
    .expect("valid regex")
});
/// `device="…"`, `microphone: …`, `hostname=…`: what a field named for a device or a computer holds.
static DEVICE_FIELD_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b([a-z_]*(?:device|microphone|mic|speaker|headset|hostname|computer|machine)[a-z_]*\s*[=:]\s*)("[^"]*"|'[^']*'|[^\s,;]+)"#,
    )
    .expect("valid regex")
});
/// What a field named for a title, a person or calendar text holds when it is quoted.
static TEXT_FIELD_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b([a-z_]*(?:title|summary|description|subject|attendees?|organizer|location|agenda|notes?|body)\s*[=:]\s*)("[^"]*"|'[^']*')"#,
    )
    .expect("valid regex")
});
static QUOTED_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""[^"\n]{2,}""#).expect("valid regex"));
/// This computer's name and the signed-in person's account name, when the system tells us.
static LOCAL_NAMES: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut names = Vec::new();
    if let Ok(output) = std::process::Command::new("hostname").output()
        && output.status.success()
    {
        let full = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let short = full.split('.').next().unwrap_or_default().to_owned();
        names.extend([full, short]);
    }
    if let Some(user) = std::env::var_os("USER").or_else(|| std::env::var_os("USERNAME")) {
        names.push(user.to_string_lossy().into_owned());
    }
    names.retain(|name| name.chars().count() >= 3);
    names.sort_by_key(|name| std::cmp::Reverse(name.len()));
    names.dedup();
    names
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

/// The text without terminal control sequences. The log is coloured for a terminal, and a
/// sequence in the middle of a value would hide it from the rules below. Handles CSI (`ESC [`
/// or 0x9B, up to a final byte 0x40-0x7E), OSC (`ESC ]` or 0x9D, up to BEL or ST), the other
/// string sequences (DCS, SOS, PM, APC, up to ST) and short `ESC` sequences. A string sequence
/// that never ends takes the rest of the line with it, so nothing after it can leak.
///
/// It never drops a character that might be the start of a secret: after a short `ESC` sequence
/// the next character stays (a stray letter in a log line is harmless, a lost `s` of `sk-` is
/// not), and a CSI with no parameters that goes straight to a letter keeps that letter. The one
/// place this can still lose a character is a CSI whose parameters run directly into a secret,
/// where the secret's first character is indistinguishable from the sequence's final byte.
fn strip_ansi(value: &str) -> String {
    use std::{iter::Peekable, str::Chars};
    let mut plain = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    // Skips to the end of a string sequence: BEL (OSC only) or ST (`ESC \` or 0x9C).
    fn skip_string(chars: &mut Peekable<Chars<'_>>, bel_ends: bool) {
        while let Some(next) = chars.next() {
            match next {
                '\u{7}' if bel_ends => return,
                '\u{9c}' => return,
                '\u{1b}' if chars.peek() == Some(&'\\') => {
                    chars.next();
                    return;
                }
                _ => {}
            }
        }
    }
    fn skip_csi(chars: &mut Peekable<Chars<'_>>) {
        // No parameters and straight to a letter: leave the letter, it may be text.
        if chars.peek().is_some_and(char::is_ascii_alphabetic) {
            return;
        }
        for next in chars.by_ref() {
            if ('\u{40}'..='\u{7e}').contains(&next) {
                return;
            }
        }
    }
    while let Some(character) = chars.next() {
        match character {
            '\u{9b}' => skip_csi(&mut chars),
            '\u{9d}' => skip_string(&mut chars, true),
            '\u{1b}' => match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    skip_csi(&mut chars);
                }
                Some(']') => {
                    chars.next();
                    skip_string(&mut chars, true);
                }
                Some('P' | 'X' | '^' | '_') => {
                    chars.next();
                    skip_string(&mut chars, false);
                }
                _ => {
                    // A short sequence: the ESC and its intermediates go, and its final byte
                    // when it is one that no secret starts with. Anything else stays.
                    let mut intermediates = false;
                    while chars
                        .peek()
                        .is_some_and(|next| ('\u{20}'..='\u{2f}').contains(next))
                    {
                        intermediates = true;
                        chars.next();
                    }
                    let known = if intermediates {
                        |c: char| {
                            c.is_ascii_digit()
                                || c.is_ascii_uppercase()
                                || matches!(c, '<' | '=' | '>')
                        }
                    } else {
                        |c: char| c.is_ascii_digit() || "=>DEHMNOZ".contains(c)
                    };
                    if chars.peek().copied().is_some_and(known) {
                        chars.next();
                    }
                }
            },
            _ => plain.push(character),
        }
    }
    plain
}

/// The log line with its control sequences read two ways, keeping the one that hides more: the
/// grammar reading (sequences and their final bytes removed) and the plain one (only the control
/// bytes turned into spaces). A byte that could end a sequence or start a secret is ambiguous;
/// whichever reading is right is the one that finds the secret.
fn redact_sensitive_text(value: &str, home_dir: Option<&str>) -> String {
    if !value.contains(['\u{1b}', '\u{9b}', '\u{9d}']) {
        return redact_plain(value.to_owned(), home_dir);
    }
    let grammar = redact_plain(strip_ansi(value), home_dir);
    let plain = redact_plain(
        value.replace(['\u{1b}', '\u{9b}', '\u{9d}', '\u{9c}', '\u{7}'], " "),
        home_dir,
    );
    let hidden = |text: &str| {
        ["_REDACTED]", "[PATH]", "[HOME]"]
            .iter()
            .map(|marker| text.matches(marker).count())
            .sum::<usize>()
    };
    if hidden(&plain) > hidden(&grammar) {
        plain
    } else {
        grammar
    }
}

fn redact_plain(mut redacted: String, home_dir: Option<&str>) -> String {
    if let Some(home) = home_dir {
        redacted = redacted.replace(home, "[HOME]");
    }
    // Web addresses first: their query strings carry tokens, and their paths look like folders.
    redacted = URL_REGEX.replace_all(&redacted, "$1$2").into_owned();
    redacted = JWT_REGEX
        .replace_all(&redacted, "[SECRET_REDACTED]")
        .into_owned();
    redacted = SK_KEY_REGEX
        .replace_all(&redacted, "[SECRET_REDACTED]")
        .into_owned();
    redacted = KEYED_SECRET_REGEX
        .replace_all(&redacted, "$1[SECRET_REDACTED]")
        .into_owned();
    redacted = SECRET_REGEX
        .replace_all(&redacted, "$1[SECRET_REDACTED]")
        .into_owned();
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
    redacted = UNIX_PATH_REGEX
        .replace_all(&redacted, "$1[PATH]/$2")
        .into_owned();
    redacted = WINDOWS_PATH_REGEX
        .replace_all(&redacted, "[PATH]/$1")
        .into_owned();
    redacted = OWNED_DEVICE_REGEX
        .replace_all(&redacted, "[DEVICE_REDACTED]")
        .into_owned();
    redacted = DEVICE_FIELD_REGEX
        .replace_all(&redacted, "$1[DEVICE_REDACTED]")
        .into_owned();
    for name in LOCAL_NAMES.iter() {
        redacted = replace_whole_word(&redacted, name, "[DEVICE_REDACTED]");
    }
    redacted = TEXT_FIELD_REGEX
        .replace_all(&redacted, "$1\"[TEXT_REDACTED]\"")
        .into_owned();
    // A warning about a meeting or a calendar can quote its title or text, in any form.
    let lowered = redacted.to_lowercase();
    if ["calendar", "meeting", "event", "invite"]
        .iter()
        .any(|word| lowered.contains(word))
    {
        redacted = QUOTED_REGEX
            .replace_all(&redacted, "\"[TEXT_REDACTED]\"")
            .into_owned();
    }
    redacted
}

/// Replaces `needle` where it stands alone as a word, whatever its case.
fn replace_whole_word(text: &str, needle: &str, with: &str) -> String {
    let lowered = text.to_lowercase();
    let needle = needle.to_lowercase();
    // Lowercasing can change a text's length (rare): leave such a line as it is.
    if needle.is_empty() || lowered.len() != text.len() {
        return text.to_owned();
    }
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut out = String::with_capacity(text.len());
    let mut rest = 0;
    while let Some(found) = lowered[rest..].find(&needle) {
        let start = rest + found;
        let end = start + needle.len();
        let alone = !word(text[..start].chars().next_back()) && !word(text[end..].chars().next());
        out.push_str(&text[rest..start]);
        out.push_str(if alone { with } else { &text[start..end] });
        rest = end;
    }
    out.push_str(&text[rest..]);
    out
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
    super::analytics::send_explicit("app_crash", &crash_properties(&crash.0));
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

#[cfg(test)]
pub(super) fn remember_log_line_for_test(line: &str) {
    remember_log_line(line);
}

#[cfg(test)]
pub(super) fn recent_log_test_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// A value that reads as a secret to the cleaner but is not written out in this file whole, so
    /// the repository's own secret scan has nothing to find.
    fn fake(parts: &[&str]) -> String {
        parts.concat()
    }

    fn cleaned(line: &str) -> String {
        redact_sensitive_text(line, Some("/Users/alice"))
    }

    #[test]
    fn token_key_and_secret_values_are_hidden_in_every_form() {
        let value = fake(&["abc123", "DEF456", "ghi"]);
        for name in [
            "access_token=",
            "refresh_token: ",
            "token=",
            "api-key=",
            "apikey: ",
            "client_secret=",
            "password=",
            "key=",
        ] {
            let line = format!("WARN call failed {name}{value}");
            let out = cleaned(&line);
            assert!(!out.contains(&value), "{line} -> {out}");
            assert!(out.contains("[SECRET_REDACTED]"), "{line} -> {out}");
        }
        let quoted = cleaned(&format!("WARN call failed password=\"{value}\""));
        assert!(!quoted.contains(&value), "{quoted}");
        // The name stays, so the line still says what failed.
        assert!(cleaned(&format!("WARN x access_token={value}")).contains("access_token="));
    }

    #[test]
    fn provider_keys_are_hidden() {
        for key in [
            fake(&["sk-", "proj-AbCdEf0123456789xyz"]),
            fake(&["sk-", "ant-api03-AbCdEf0123456789"]),
            fake(&["sk-", "or-v1-0123456789abcdef"]),
        ] {
            let out = cleaned(&format!("ERROR request rejected for {key} at upstream"));
            assert!(!out.contains(&key), "{out}");
            assert!(out.contains("[SECRET_REDACTED]"), "{out}");
        }
    }

    #[test]
    fn a_jwt_is_hidden() {
        // check-clean:allow-start made-up token pieces for the redaction test
        let jwt = fake(&[
            "eyJhbGciOiJIUzI1NiJ9",
            ".",
            "eyJzdWIiOiJ1c2VyLTEifQ",
            ".",
            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
        ]);
        // check-clean:allow-end
        let out = cleaned(&format!("WARN verify failed for {jwt}"));
        assert!(!out.contains("eyJ"), "{out}");
        assert!(out.contains("[SECRET_REDACTED]"), "{out}");
    }

    #[test]
    fn a_bearer_value_is_hidden() {
        let value = fake(&["abcdef", "0123456789ZZ"]);
        let out = cleaned(&format!("WARN sent Authorization: Bearer {value} upstream"));
        assert!(!out.contains(&value), "{out}");
        assert!(out.contains("Bearer [SECRET_REDACTED]"), "{out}");
    }

    #[test]
    fn paths_outside_home_keep_only_the_file_name() {
        let out = cleaned("WARN open failed /Volumes/Work Drive/Clients/acme/call.mp3 busy");
        assert!(!out.contains("Clients") && !out.contains("acme"), "{out}");
        let out = cleaned("WARN open failed \"/var/folders/xy/T/takeaway/audio.wav\"");
        assert!(
            out.contains("[PATH]/audio.wav") && !out.contains("folders"),
            "{out}"
        );
        // check-clean:allow-start made-up Windows path for the redaction test
        let out = cleaned(r"WARN open failed C:\Users\Sarah\Desktop\plan.docx");
        // check-clean:allow-end
        assert!(
            out.contains("[PATH]/plan.docx") && !out.contains("Sarah"),
            "{out}"
        );
        // Under home, the existing rule still applies.
        assert!(cleaned("WARN x /Users/alice/notes/a.md").contains("[HOME]/notes/a.md"));
    }

    #[test]
    fn web_addresses_keep_only_the_host() {
        let out = cleaned(
            "WARN GET https://user:pw@api.example.com:8443/v1/meetings/42?token=zzz&q=acme failed",
        );
        assert!(out.contains("https://api.example.com"), "{out}");
        for gone in ["meetings", "acme", "zzz", "user:pw", "8443"] {
            assert!(!out.contains(gone), "{gone} in {out}");
        }
        assert_eq!(
            cleaned("WARN ws wss://rt.example.com/stream?a=1 closed"),
            "WARN ws wss://rt.example.com closed"
        );
    }

    #[test]
    fn device_and_computer_names_are_hidden() {
        assert!(!cleaned("WARN audio input changed to Sarah's AirPods Pro").contains("Sarah"));
        assert!(
            !cleaned("WARN audio::capture device=\"Studio Display Microphone\" lost")
                .contains("Studio")
        );
        assert!(!cleaned("INFO host hostname=Sarahs-MacBook.local up").contains("Sarahs"));
        assert!(!cleaned("WARN machine: Sarahs-iMac failed").contains("Sarahs"));
        // This computer's own name, wherever it appears, as a whole word only.
        assert_eq!(
            replace_whole_word("WARN on Sarahs-Mac and macOS", "sarahs-mac", "[D]"),
            "WARN on [D] and macOS"
        );
        assert_eq!(replace_whole_word("machine", "mac", "[D]"), "machine");
    }

    #[test]
    fn meeting_and_calendar_text_is_masked() {
        let out =
            cleaned("WARN calendar sync skipped event \"Layoffs planning with HR\" for alice");
        assert!(!out.contains("Layoffs"), "{out}");
        let out = cleaned("WARN note save failed title: \"Acme exit call\" summary='Board only'");
        assert!(!out.contains("Acme") && !out.contains("Board"), "{out}");
        // Lines about something else keep their quoted words.
        assert!(cleaned("WARN audio \"device changed\"").contains("device changed"));
    }

    #[test]
    fn every_kind_of_control_sequence_is_removed_and_hides_nothing_after_it() {
        let token = fake(&["abc123", "DEF456", "ghi"]);
        let rest = format!(
            "access_token={token} open /Volumes/Work/Clients/acme/a.wav at https://api.example.com/v1/x?y=1"
        );
        let sequences = [
            "\u{1b}[31m",
            "\u{1b}[2~",
            "\u{1b}[?25l",
            "\u{1b}]0;window title\u{7}",
            "\u{1b}]8;;https://host.example.com/v1?token=SECRETLINK\u{1b}\\",
            "\u{1b}]8;;https://host.example.com/v1?token=SECRETLINK\u{7}",
            "\u{1b}(B",
            "\u{1b}=",
            "\u{9b}31m",
            "\u{9d}0;title\u{7}",
            "\u{1b}Pq data\u{1b}\\",
        ];
        for sequence in sequences {
            let out = cleaned(&format!("WARN {sequence}{rest}"));
            assert!(
                !out.contains('\u{1b}') && !out.contains('\u{9b}') && !out.contains('\u{9d}'),
                "{sequence:?}: {out:?}"
            );
            assert!(out.contains("WARN"), "{sequence:?}: {out}");
            for hidden in ["DEF456", "abc123", "SECRETLINK", "acme", "/v1/x"] {
                assert!(!out.contains(hidden), "{sequence:?} left {hidden}: {out}");
            }
        }
        // A sequence that never ends takes the rest of the line, so nothing after it leaks.
        let out = cleaned(&format!("WARN \u{1b}]0;unfinished {rest}"));
        assert!(!out.contains("DEF456"), "{out}");
        assert_eq!(strip_ansi("plain text, no codes"), "plain text, no codes");
    }

    #[test]
    fn a_sequence_never_eats_the_first_character_of_a_secret_after_it() {
        let secrets = [
            fake(&["sk-", "ant-api03-AbCdEf0123456789"]),
            fake(&[
                "eyJhbGciOiJIUzI1NiJ9",
                ".",
                "eyJzdWIiOiJ1c2VyLTEifQ",
                ".",
                "abcDEF123",
            ]),
        ];
        for secret in &secrets {
            for sequence in [
                "\u{1b}",
                "\u{1b}(",
                "\u{1b}[",
                "\u{9b}",
                "\u{1b}7",
                "\u{1b}D",
                "\u{1b}(B",
                "\u{1b}[0m",
            ] {
                let out = cleaned(&format!("WARN key {sequence}{secret} after"));
                assert!(
                    !out.contains(&secret[1..]) && !out.contains(&secret[3..]),
                    "{sequence:?} left {secret}: {out}"
                );
            }
        }
        for prefix in ["\u{1b}", "\u{1b}(", "\u{1b}[", "\u{9b}", "\u{1b}D"] {
            let out = cleaned(&format!(
                "WARN sent Authorization: {prefix}Bearer abcdefgh12345678ijkl"
            ));
            assert!(!out.contains("abcdefgh12345678ijkl"), "{prefix:?}: {out}");
        }
    }

    #[test]
    fn colour_codes_never_reach_the_report_and_never_hide_a_value() {
        let _recent_log = recent_log_test_guard();
        let token = fake(&["abc123", "DEF456", "ghi"]);
        let line = format!(
            "\u{1b}[2m2026-12-21T14:24:47Z\u{1b}[0m \u{1b}[33m WARN\u{1b}[0m \u{1b}[2mdesktop_gpui\u{1b}[0m: sync failed access_token=\u{1b}[1m{}\u{1b}[0m{} open /Volumes/Work/Clients/acme/a.wav\n",
            &token[..6],
            &token[6..],
        );
        let mut out = Vec::new();
        {
            let mut writer = RedactingWriter::with_home_dir(&mut out, Some("/Users/alice".into()));
            writer.write_all(line.as_bytes()).unwrap();
        }
        let written = String::from_utf8(out).unwrap();
        assert!(!written.contains('\u{1b}'), "{written:?}");
        assert!(
            written.contains("WARN") && written.contains("sync failed"),
            "{written}"
        );
        assert!(
            !written.contains(&token) && !written.contains("DEF456"),
            "{written}"
        );
        assert!(!written.contains("acme"), "{written}");
        let kept = recent_log().join("\n");
        assert!(
            !kept.contains('\u{1b}') && !kept.contains("DEF456"),
            "{kept:?}"
        );
    }

    #[test]
    fn a_cleaned_report_previews_what_it_sends() {
        let _recent_log = recent_log_test_guard();
        let mut out = Vec::new();
        {
            let mut writer = RedactingWriter::with_home_dir(&mut out, Some("/Users/alice".into()));
            writeln!(
                writer,
                "WARN sync failed access_token={} at https://api.example.com/v1/x?y=1",
                fake(&["abc123", "DEF456", "ghi"])
            )
            .unwrap();
            writeln!(writer, "ERROR open /Volumes/Work/Clients/acme/a.wav failed").unwrap();
        }
        let mut form = crate::telemetry::ProblemReportForm::default();
        form.toggle_include_logs();
        form.toggle_logs_preview();
        let preview = form.preview_logs("It broke").expect("preview shows logs");
        let sent = form.begin_send("It broke").expect("send builds the body");
        assert_eq!(sent.logs.as_deref(), Some(preview.as_str()));
        for hidden in [
            &fake(&["abc123", "DEF456", "ghi"])[..],
            "/v1/x",
            "Clients",
            "acme",
        ] {
            assert!(!preview.contains(hidden), "{hidden} in {preview}");
        }
        assert!(preview.contains("api.example.com"), "{preview}");
    }

    #[test]
    fn the_recent_log_keeps_the_last_redacted_lines() {
        let _recent_log = recent_log_test_guard();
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
