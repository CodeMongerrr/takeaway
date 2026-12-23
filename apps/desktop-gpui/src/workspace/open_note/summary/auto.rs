//! Notes that write themselves, and those made while the plan's hours were out, which the whole
//! transcript rewrites.

use desktop_runtime::{DocumentId, Result, RuntimeHandle, SessionId};
use gpui::Context;
use serde_json::{Value, json};

use super::{MIN_CHARACTERS, MIN_WORDS};
use super::{SummaryEvent, SummaryJobs, SummaryTrigger, load_model, transcript_counts};
use crate::meeting::model::failure;

/// What an uploaded or imported transcript leads to.
#[derive(Debug, PartialEq)]
pub(super) enum AutoSummary {
    Generate,
    Skip,
    /// The "No clean notes this time" warning, with its reason.
    TooShort(String),
}

/// The enhancer after a transcript lands: only for an empty summary after audio
/// (`if_empty`), and always after a subtitle import. Without a usable model, or (`if_empty`)
/// with a summary that has content, nothing is generated.
pub(super) async fn auto_summary(
    runtime: &RuntimeHandle,
    session: SessionId,
    if_empty: bool,
    hosted_access: bool,
) -> Result<AutoSummary> {
    due(runtime, session, if_empty, if_empty, hosted_access).await
}

/// `auto_summary`, where notes for part of a transcript don't wait for all of it.
async fn due(
    runtime: &RuntimeHandle,
    session: SessionId,
    if_empty: bool,
    whole: bool,
    hosted_access: bool,
) -> Result<AutoSummary> {
    let model = load_model(runtime)?.receive().await?;
    if !model.configured || (model.hosted && !hosted_access) {
        return Ok(AutoSummary::Skip);
    }
    if if_empty {
        let id = session.clone();
        let rows = runtime
            .submit(move |services| async move {
                services
                    .executor
                    .execute(
                        "SELECT s.title, d.body FROM session_documents d JOIN sessions s ON s.id = d.session_id
                         WHERE d.session_id = ?1 AND d.kind IN ('summary', 'template_output') AND d.deleted_at IS NULL \
                         UNION ALL SELECT NULL, NULL FROM app_settings WHERE id = 'capture_lifecycle_pending:' || ?1"
                            .into(),
                        vec![json!(id)],
                    )
                    .await
                    .map_err(failure)
            })?
            .receive()
            .await?;
        let text = |row: &Value, key: &str| row[key].as_str().unwrap_or_default().to_owned();
        if rows.iter().any(|row| {
            (whole && row["title"].is_null())
                || super::super::summary_has_content(&text(row, "body"), &text(row, "title"))
        }) {
            return Ok(AutoSummary::Skip);
        }
    }
    let (transcripts, words, characters) = transcript_counts(runtime, session).await?;
    // The skip reasons.
    Ok(if transcripts == 0 || words == 0 {
        AutoSummary::Skip
    } else if words < MIN_WORDS || characters < MIN_CHARACTERS {
        AutoSummary::TooShort("Not enough was said to write notes.".to_owned())
    } else {
        AutoSummary::Generate
    })
}

/// Records the notes just written from part of a transcript.
pub(super) async fn remember(
    runtime: &RuntimeHandle,
    session: &SessionId,
    document: &DocumentId,
    body: &str,
) -> Result<()> {
    let key = format!("partial_notes:{}", session.0);
    let marker = json!({"document": document, "body": body}).to_string();
    runtime
        .submit(move |services| async move {
            services
                .executor
                .execute(
                    "INSERT OR REPLACE INTO app_settings (id, value_json) VALUES (?, ?)".into(),
                    vec![json!(key), json!(marker)],
                )
                .await
                .map_err(failure)
        })?
        .receive()
        .await?;
    Ok(())
}

/// The notes written from part of this session's transcript, and whether they are still as
/// written.
pub(super) async fn partial_notes(
    runtime: &RuntimeHandle,
    session: SessionId,
) -> Result<Option<(DocumentId, bool)>> {
    let rows = runtime
        .submit(move |services| async move {
            services
                .executor
                .execute(
                    "SELECT json_extract(a.value_json, '$.document') AS document, \
                     d.body = json_extract(a.value_json, '$.body') AS untouched \
                     FROM app_settings a LEFT JOIN session_documents d \
                     ON d.id = json_extract(a.value_json, '$.document') AND d.deleted_at IS NULL \
                     WHERE a.id = 'partial_notes:' || ?"
                        .into(),
                    vec![json!(session)],
                )
                .await
                .map_err(failure)
        })?
        .receive()
        .await?;
    Ok(rows.first().and_then(|row| {
        let document = DocumentId(row["document"].as_str()?.into());
        Some((document, row["untouched"].as_i64() == Some(1)))
    }))
}

impl SummaryJobs {
    /// Words arrived from a later pass. A complete transcript gets notes, or rewrites the ones
    /// made from part of it; an incomplete one (no hours left) gets notes once. Notes the
    /// person has changed are never touched.
    pub(crate) fn transcript_landed(
        &mut self,
        runtime: RuntimeHandle,
        session: SessionId,
        complete: bool,
        cx: &mut Context<Self>,
    ) {
        let hosted_access = crate::product::account::has(crate::product::account::LANGUAGE, cx);
        cx.spawn(async move |this, cx| {
            let Ok(partial) = partial_notes(&runtime, session.clone()).await else {
                return;
            };
            let write = match &partial {
                Some(_) => complete,
                None if complete => false,
                None => matches!(
                    due(&runtime, session.clone(), true, false, hosted_access).await,
                    Ok(AutoSummary::Generate)
                ),
            };
            let _ = this.update(cx, |this, cx| {
                let (target, trigger) = match partial {
                    Some((document, true)) if write => {
                        (Some(document), SummaryTrigger::Auto { if_empty: false })
                    }
                    None if complete => {
                        let uploads = crate::meeting::upload::Uploads::global(cx);
                        uploads.update(cx, |uploads, cx| uploads.retried(&session, cx));
                        return this.claim_auto_summary(runtime, session, cx);
                    }
                    None if write => (None, SummaryTrigger::Partial),
                    _ => return,
                };
                this.generate(runtime, session.clone(), target, None, trigger, cx);
                cx.emit(SummaryEvent::AutoStarted(session));
            });
        })
        .detach();
    }
}
