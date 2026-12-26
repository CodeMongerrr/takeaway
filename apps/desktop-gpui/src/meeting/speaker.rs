//! Local user ("This is me") speaker identity and GPUI transcript rendering helper.

use desktop_runtime::{Result, Services};
use serde_json::{Value, json};
use sqlx::SqliteConnection;
pub use takeaway_transcript::{
    DEFAULT_SELF_LABEL, RenderTranscriptEntry, SELF_HUMAN_ID_SETTING_KEY, TranscriptSelfOverride,
    is_imported_source, parse_metadata_self_override, parse_self_human_id, parse_speaker_context,
    render_meeting_transcript_segments as render_transcript_segments,
    render_session_transcript_segments,
};
use takeaway_transcript::{RenderTranscriptHuman, SpeakerContext};

use super::model::failure;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelfIdentity {
    pub human_id: Option<String>,
    pub name: Option<String>,
}

impl SelfIdentity {
    pub fn from_human(human_id: Option<String>, name: Option<&str>) -> Self {
        let human_id = human_id
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty());
        let name = human_id.as_ref().and_then(|_| {
            name.map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
        });
        Self { human_id, name }
    }

    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(DEFAULT_SELF_LABEL)
    }

    pub fn render_human(&self) -> Option<RenderTranscriptHuman> {
        let human_id = self.human_id.as_ref()?;
        Some(RenderTranscriptHuman {
            human_id: human_id.clone(),
            name: self.name.clone().unwrap_or_default(),
        })
    }
}

pub fn encode_self_human_id(id: &str) -> Result<String> {
    serde_json::to_string(id.trim()).map_err(failure)
}

pub fn parse_metadata_self_human_id(metadata_json: Option<&str>) -> Option<String> {
    match parse_metadata_self_override(metadata_json) {
        TranscriptSelfOverride::Human(id) => Some(id),
        TranscriptSelfOverride::Inherit | TranscriptSelfOverride::Anonymous => None,
    }
}

pub fn with_metadata_self_human_id(
    metadata_json: Option<&str>,
    self_human_id: Option<&str>,
) -> Result<String> {
    let self_human_id = self_human_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or("");
    let mut object = match metadata_json.filter(|raw| !raw.trim().is_empty()) {
        Some(raw) => serde_json::from_str::<Value>(raw)
            .ok()
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default(),
        None => serde_json::Map::new(),
    };
    object.insert(SELF_HUMAN_ID_SETTING_KEY.to_owned(), json!(self_human_id));
    serde_json::to_string(&Value::Object(object)).map_err(failure)
}

pub fn without_metadata_self_human_id(metadata_json: Option<&str>) -> Result<Option<String>> {
    let Some(raw) = metadata_json.filter(|raw| !raw.trim().is_empty()) else {
        return Ok(None);
    };
    let Ok(Value::Object(mut object)) = serde_json::from_str::<Value>(raw) else {
        return Ok(None);
    };
    if object.remove(SELF_HUMAN_ID_SETTING_KEY).is_none() {
        return Ok(None);
    }
    serde_json::to_string(&Value::Object(object))
        .map(Some)
        .map_err(failure)
}

pub fn remap_metadata_self_human_id(
    metadata_json: &str,
    from_id: &str,
    to_id: &str,
) -> Result<Option<String>> {
    let Ok(Value::Object(mut object)) = serde_json::from_str::<Value>(metadata_json) else {
        return Ok(None);
    };
    if object
        .get(SELF_HUMAN_ID_SETTING_KEY)
        .and_then(Value::as_str)
        .map(str::trim)
        != Some(from_id)
    {
        return Ok(None);
    }
    object.insert(SELF_HUMAN_ID_SETTING_KEY.to_owned(), json!(to_id));
    serde_json::to_string(&Value::Object(object))
        .map(Some)
        .map_err(failure)
}

pub async fn load_human_identity(services: &Services, human_id: String) -> Result<SelfIdentity> {
    let humans = services
        .executor
        .execute(
            "SELECT name FROM humans WHERE id = ? AND deleted_at IS NULL LIMIT 1".into(),
            vec![json!(human_id)],
        )
        .await
        .map_err(failure)?;
    let Some(human) = humans.first() else {
        return Ok(SelfIdentity::default());
    };
    Ok(SelfIdentity::from_human(
        Some(human_id),
        human["name"].as_str(),
    ))
}

pub async fn load_self_identity(services: &Services) -> Result<SelfIdentity> {
    let rows = services
        .executor
        .execute(
            "SELECT value_json FROM app_settings WHERE id = ? LIMIT 1".into(),
            vec![json!(SELF_HUMAN_ID_SETTING_KEY)],
        )
        .await
        .map_err(failure)?;
    let Some(human_id) = rows
        .first()
        .and_then(|row| row["value_json"].as_str())
        .and_then(parse_self_human_id)
    else {
        return Ok(SelfIdentity::default());
    };
    load_human_identity(services, human_id).await
}

/// Resolves the microphone speaker identity for a single transcript row: if the transcript
/// recorded a per-transcript `self_human_id` in `metadata_json` (for example from a canonical
/// import), preserve that identity instead of substituting the local profile's global
/// `"This is me"` setting.
pub async fn load_transcript_self_identity(
    services: &Services,
    metadata_json: Option<&str>,
) -> Result<SelfIdentity> {
    match parse_metadata_self_override(metadata_json) {
        TranscriptSelfOverride::Human(human_id) => load_human_identity(services, human_id).await,
        TranscriptSelfOverride::Anonymous => Ok(SelfIdentity::default()),
        TranscriptSelfOverride::Inherit => load_self_identity(services).await,
    }
}

pub async fn load_session_speaker_context(
    services: &Services,
    session_id: &str,
) -> Result<Option<SpeakerContext>> {
    let rows = services
        .executor
        .execute(
            "SELECT metadata_json, (COALESCE(event_id, '') <> '') AS has_event FROM sessions WHERE id = ? AND deleted_at IS NULL LIMIT 1".into(),
            vec![json!(session_id)],
        )
        .await
        .map_err(failure)?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    if let Some(context) = parse_speaker_context(row["metadata_json"].as_str()) {
        return Ok(Some(context));
    }
    if row["has_event"].as_i64().unwrap_or(0) == 0 {
        return Ok(None);
    }
    let participants = services
        .executor
        .execute(
            "SELECT DISTINCT p.human_id, COALESCE(NULLIF(h.name, ''), p.display_name, '') AS name FROM session_participants p LEFT JOIN humans h ON h.id = p.human_id AND h.deleted_at IS NULL WHERE p.session_id = ? AND p.deleted_at IS NULL AND p.human_id <> '' AND p.source <> 'excluded'".into(),
            vec![json!(session_id)],
        )
        .await
        .map_err(failure)?
        .into_iter()
        .map(|row| serde_json::from_value::<RenderTranscriptHuman>(row).map_err(failure))
        .collect::<Result<Vec<_>>>()?;
    Ok(SpeakerContext::calendar_call(participants))
}

pub async fn set_self_human_id(conn: &mut SqliteConnection, id: &str, now: &str) -> Result<()> {
    let id = id.trim();
    if id.is_empty() {
        return clear_self_human_id(conn).await;
    }
    let exists: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM humans WHERE id = ? AND deleted_at IS NULL LIMIT 1")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(failure)?;
    if exists.is_none() {
        return clear_self_human_id(conn).await;
    }
    let encoded = encode_self_human_id(id)?;
    sqlx::query(
        "INSERT INTO app_settings (id, value_json, updated_at) VALUES (?, ?, ?)
         ON CONFLICT(id) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
    )
    .bind(SELF_HUMAN_ID_SETTING_KEY)
    .bind(encoded)
    .bind(now)
    .execute(&mut *conn)
    .await
    .map_err(failure)?;
    Ok(())
}

pub async fn clear_self_human_id(conn: &mut SqliteConnection) -> Result<()> {
    sqlx::query("DELETE FROM app_settings WHERE id = ?")
        .bind(SELF_HUMAN_ID_SETTING_KEY)
        .execute(&mut *conn)
        .await
        .map_err(failure)?;
    Ok(())
}

pub async fn clear_self_human_id_if_matches(
    conn: &mut SqliteConnection,
    human_id: &str,
) -> Result<()> {
    let current: Option<String> =
        sqlx::query_scalar("SELECT value_json FROM app_settings WHERE id = ? LIMIT 1")
            .bind(SELF_HUMAN_ID_SETTING_KEY)
            .fetch_optional(&mut *conn)
            .await
            .map_err(failure)?;
    if current.as_deref().and_then(parse_self_human_id).as_deref() == Some(human_id) {
        clear_self_human_id(conn).await?;
    }
    Ok(())
}

pub async fn remap_self_human_id_if_matches(
    conn: &mut SqliteConnection,
    from_id: &str,
    to_id: &str,
    now: &str,
) -> Result<()> {
    let current: Option<String> =
        sqlx::query_scalar("SELECT value_json FROM app_settings WHERE id = ? LIMIT 1")
            .bind(SELF_HUMAN_ID_SETTING_KEY)
            .fetch_optional(&mut *conn)
            .await
            .map_err(failure)?;
    if current.as_deref().and_then(parse_self_human_id).as_deref() == Some(from_id) {
        set_self_human_id(conn, to_id, now).await?;
    }
    Ok(())
}
