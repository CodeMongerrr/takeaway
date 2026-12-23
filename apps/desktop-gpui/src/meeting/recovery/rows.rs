//! The recovery passes, each holding its note's lease, which a new recording may take over.

use super::*;

/// Transcribes what each interrupted capture left behind, holding that note's activity lease so
/// a recording or upload can't start in it meanwhile. A note already busy is left for later.
pub async fn recover_startup_rows(
    runtime: &RuntimeHandle,
    vault: PathBuf,
    activities: Activities,
    resolver: RecoveryResolver,
    rows: Vec<serde_json::Value>,
) -> Result<Vec<InterruptedCapture>> {
    let mut reports = Vec::new();
    for row in rows {
        let session = row["id"]
            .as_str()
            .and_then(|id| id.strip_prefix("capture_lifecycle_pending:"))
            .map(|id| SessionId(id.into()));
        let lease = match session.map(|session| activities.acquire_for_recovery(session)) {
            Some(Ok(lease)) => Some(lease),
            Some(Err(ServiceError::Busy)) => continue,
            Some(Err(error)) => return Err(error),
            None => None,
        };
        let stop = lease.as_ref().map(|(_, stop)| stop.clone());
        if let Some(report) = recover_marker_row(
            runtime,
            &vault,
            &activities,
            &resolver,
            row,
            stop.unwrap_or_default(),
        )
        .await?
        {
            // Sent as each settles: quitting mid-pass must not lose it.
            send_completed(runtime, &report);
            let refused = report.result.as_ref().is_err_and(is_refusal);
            if report.result.as_ref().is_err_and(is_busy) {
                *activities
                    .busy_note
                    .lock()
                    .unwrap_or_else(|p| p.into_inner()) = Some(report.session.clone());
            }
            reports.push(report);
            if refused {
                break;
            }
        }
    }
    Ok(reports)
}

/// Resumes interrupted-capture recovery for one session after it becomes accessible (for example
/// once a locked note is revealed). Returns `Ok(None)` if no marker exists, the note is still
/// locked/orphaned, or another capture/upload/recovery activity already holds the session.
pub async fn recover_session(
    runtime: &RuntimeHandle,
    vault: PathBuf,
    activities: Activities,
    resolver: RecoveryResolver,
    session: SessionId,
) -> Result<Option<InterruptedCapture>> {
    let (_lease, stop) = match activities.acquire_for_recovery(session.clone()) {
        Ok(lease) => lease,
        Err(ServiceError::Busy) => return Ok(None),
        Err(error) => return Err(error),
    };
    let key = format!("capture_lifecycle_pending:{}", session.0);
    let rows = runtime
        .submit(move |services| async move {
            services
                .executor
                .execute(
                    "SELECT a.id, a.value_json, COALESCE(s.title, '') AS title \
                     FROM app_settings a \
                     LEFT JOIN sessions s ON s.id = substr(a.id, 27) \
                     WHERE a.id = ? \
                     LIMIT 1"
                        .into(),
                    vec![json!(key)],
                )
                .await
                .map_err(failure)
        })?
        .receive()
        .await?;
    let Some(row) = rows.into_iter().next() else {
        return Ok(None);
    };
    let report = recover_marker_row(runtime, &vault, &activities, &resolver, row, stop).await?;
    if let Some(report) = &report {
        send_completed(runtime, report);
    }
    Ok(report)
}

fn send_completed(runtime: &RuntimeHandle, report: &InterruptedCapture) {
    if report.result.is_ok() {
        crate::product::local::webhooks::dispatch(
            runtime,
            crate::product::local::webhooks::Trigger::MeetingCompleted,
            report.session.clone(),
        );
    }
}

/// Each note's pieces of audio still on disk.
pub(super) async fn pieces_left(
    vault: &Path,
    rows: &[serde_json::Value],
) -> Result<std::collections::HashMap<SessionId, usize>> {
    let directories: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            row["id"]
                .as_str()?
                .strip_prefix("capture_lifecycle_pending:")
        })
        .filter_map(|id| {
            let session = SessionId(id.into());
            let directory = crate::meeting::retention::session_directory(vault, &session).ok()?;
            Some((session, directory.join("audio-recovery")))
        })
        .collect();
    tokio::task::spawn_blocking(move || {
        directories
            .into_iter()
            .map(|(session, directory)| {
                let left = std::fs::read_dir(directory).map_or(0, |entries| {
                    entries
                        .flatten()
                        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                        .count()
                });
                (session, left)
            })
            .collect()
    })
    .await
    .map_err(failure)
}

/// The note that was refused as busy goes last this time.
pub(super) fn busy_note_last(activities: &Activities, rows: &mut [serde_json::Value]) {
    let busy = activities
        .busy_note
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .take();
    if let Some(busy) = busy
        && let Some(at) = rows.iter().position(|row| {
            row["id"]
                .as_str()
                .is_some_and(|id| id.ends_with(busy.0.as_ref()))
        })
    {
        rows.rotate_left(at + 1);
    }
}
