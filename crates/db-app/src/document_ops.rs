//! Saving a note's memo or summary, and mirroring its tasks into `action_items`, which agents read.

use std::collections::HashSet;

use serde_json::{Value, json};
use takeaway_db_execute::{DbExecutor, TransactionStatement};

pub const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;

const DEFAULT_USER_ID: &str = "00000000-0000-0000-0000-000000000000";

const OWNER_SQL: &str = "SELECT user_id FROM (SELECT owner_user_id AS user_id, updated_at, 0 AS source_priority FROM sessions WHERE owner_user_id <> '' AND deleted_at IS NULL UNION ALL SELECT id AS user_id, updated_at, 1 AS source_priority FROM humans WHERE id = owner_user_id AND id <> '' AND deleted_at IS NULL UNION ALL SELECT owner_user_id AS user_id, updated_at, 2 AS source_priority FROM chat_groups WHERE owner_user_id <> '' AND deleted_at IS NULL) ORDER BY source_priority, updated_at DESC, user_id LIMIT 1";

#[derive(Debug, thiserror::Error)]
pub enum SaveDocumentError {
    #[error("{0}")]
    Unsupported(&'static str),
    #[error("the document changed since it was read")]
    Conflict,
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Database(#[from] takeaway_db_execute::Error),
}

/// The document an edit started from, exactly as stored. An empty `updated_at` is a memo that has
/// never been saved.
#[derive(Clone, Copy, Debug)]
pub struct DocumentBase<'a> {
    pub id: &'a str,
    pub session_id: &'a str,
    pub body_format: &'a str,
    pub body: &'a str,
    pub updated_at: &'a str,
}

pub fn check_document_size(body: &str) -> Result<(), SaveDocumentError> {
    if body.len() > MAX_DOCUMENT_BYTES {
        return Err(SaveDocumentError::Unsupported(
            "Document exceeds the 16 MiB save limit; original preserved.",
        ));
    }
    Ok(())
}

/// Saves only if the stored document is still `base`, and returns the new row. With `keep`, the
/// text it replaces is kept as a version even inside the ten minutes in which typing adds none.
pub async fn save_document(
    executor: &DbExecutor,
    base: DocumentBase<'_>,
    body: &str,
    keep: bool,
) -> Result<Value, SaveDocumentError> {
    check_document_size(body)?;
    // Markdown notes are decoded for editing and the edit is stored as ProseMirror JSON.
    if !matches!(base.body_format, "prosemirror_json" | "markdown") {
        return Err(SaveDocumentError::Unsupported(
            "Document format is read-only.",
        ));
    }
    let document: Value = serde_json::from_str(body)?;
    if document.get("type").and_then(Value::as_str) != Some("doc") {
        return Err(SaveDocumentError::Unsupported(
            "Expected a ProseMirror doc root.",
        ));
    }
    if base.updated_at.is_empty() {
        // A memo upsert restricted so it can only create: a live memo that
        // appeared meanwhile (or a document of another session with this id) is a
        // conflict, never overwritten.
        return executor.execute(
            "INSERT INTO session_documents (id, session_id, kind, body_format, body, created_by, updated_by) SELECT ?, id, 'note', 'prosemirror_json', ?, owner_user_id, owner_user_id FROM sessions WHERE id = ? AND deleted_at IS NULL AND NOT EXISTS (SELECT 1 FROM session_documents WHERE session_id = sessions.id AND kind = 'note' AND deleted_at IS NULL) ON CONFLICT(id) DO UPDATE SET kind = 'note', body_format = excluded.body_format, body = excluded.body, updated_by = excluded.updated_by, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now'), deleted_at = NULL WHERE session_documents.deleted_at IS NOT NULL AND session_documents.session_id = excluded.session_id RETURNING id, session_id, body_format, body, updated_at".into(),
            vec![json!(base.id), json!(body), json!(base.session_id)],
        ).await?.into_iter().next().ok_or(SaveDocumentError::Conflict);
    }
    if keep {
        executor.execute(
            "INSERT INTO session_document_versions (id, document_id, session_id, body_format, body, source) SELECT lower(hex(randomblob(16))), id, session_id, body_format, body, 'local' FROM session_documents WHERE id = ? AND session_id = ? AND body = ? AND body_format = ? AND updated_at = ? AND deleted_at IS NULL AND body <> '' AND body <> ? AND NOT EXISTS (SELECT 1 FROM session_document_versions AS kept WHERE kept.document_id = session_documents.id AND kept.body = session_documents.body)".into(),
            vec![json!(base.id), json!(base.session_id), json!(base.body), json!(base.body_format), json!(base.updated_at), json!(body)],
        ).await?;
        executor.execute(
            "DELETE FROM session_document_versions WHERE document_id = ?1 AND id NOT IN (SELECT id FROM session_document_versions WHERE document_id = ?1 ORDER BY created_at DESC, id DESC LIMIT 50)".into(),
            vec![json!(base.id)],
        ).await?;
    }
    executor.execute(
        "UPDATE session_documents SET body = ?, body_format = 'prosemirror_json', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id = ? AND session_id = ? AND body = ? AND body_format = ? AND updated_at = ? AND deleted_at IS NULL AND EXISTS (SELECT 1 FROM sessions WHERE id = session_documents.session_id AND deleted_at IS NULL) RETURNING id, session_id, body_format, body, updated_at".into(),
        vec![json!(body), json!(base.id), json!(base.session_id), json!(base.body), json!(base.body_format), json!(base.updated_at)],
    ).await?.into_iter().next().ok_or(SaveDocumentError::Conflict)
}

#[derive(Clone, Debug, PartialEq)]
pub struct DocumentTask {
    pub id: String,
    pub order: i64,
    pub status: &'static str,
    pub text: String,
    /// The task item's content, as `JSON.stringify(task.body)`.
    pub body: String,
}

pub fn task_status(attrs: &Value) -> &'static str {
    match attrs["status"].as_str() {
        _ if attrs["status"] == true => "done",
        _ if attrs["status"] == false => "todo",
        Some("todo") => "todo",
        Some("in_progress") => "in_progress",
        Some("done") => "done",
        _ if attrs["checked"] == true => "done",
        _ => "todo",
    }
}

/// Whether a node sits inside a line of text: its own words join its neighbours' with no space.
fn inline_node(node: &Value) -> bool {
    node["text"].is_string()
        || matches!(
            node["type"].as_str(),
            Some("text" | "hardBreak" | "image" | "appLink")
        )
        || node["type"]
            .as_str()
            .is_some_and(|kind| kind.starts_with("mention-"))
}

/// Leaves keep their text. The inline parts of a line join as they are written ("Call **Riya**."
/// is "Call Riya."); blocks join with a space.
pub fn node_text(node: &Value) -> String {
    if let Some(text) = node["text"].as_str() {
        return text.to_owned();
    }
    if node["type"] == "hardBreak" {
        return " ".to_owned();
    }
    let joined = node["content"]
        .as_array()
        .map(|children| {
            let separator = if children.iter().all(inline_node) {
                ""
            } else {
                " "
            };
            children
                .iter()
                .map(node_text)
                .collect::<Vec<_>>()
                .join(separator)
        })
        .unwrap_or_default();
    joined.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Task items with an id, in document order.
pub fn document_tasks(doc: &Value) -> Vec<DocumentTask> {
    fn walk(node: &Value, seen: &mut HashSet<String>, tasks: &mut Vec<DocumentTask>) {
        if node["type"] == "taskItem"
            && let Some(id) = node["attrs"]["taskId"]
                .as_str()
                .filter(|id| !id.trim().is_empty())
            && seen.insert(id.to_owned())
        {
            let content = node["content"].as_array().cloned().unwrap_or_default();
            let text = content
                .iter()
                .find(|child| child["type"] == "paragraph")
                .map(node_text)
                .unwrap_or_default();
            tasks.push(DocumentTask {
                id: id.to_owned(),
                order: tasks.len() as i64,
                status: task_status(&node["attrs"]),
                text,
                body: Value::Array(content).to_string(),
            });
        }
        for child in node["content"].as_array().into_iter().flatten() {
            walk(child, seen, tasks);
        }
    }
    let mut tasks = Vec::new();
    walk(doc, &mut HashSet::new(), &mut tasks);
    tasks
}

/// The text a task shows: its first paragraph, trimmed. Two tasks are the same task for an
/// edit that rewrites the note when this is exactly equal.
pub fn task_text(node: &Value) -> String {
    node["content"]
        .as_array()
        .and_then(|content| content.iter().find(|child| child["type"] == "paragraph"))
        .map(node_text)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn statement(sql: String, params: Vec<Value>) -> TransactionStatement {
    TransactionStatement {
        sql,
        params,
        expected_rows_affected: None,
    }
}

/// The one guest a "Name: ..." task names, by full or first name; None when nobody or more
/// than one fits, and for a speaker label.
fn named_guest<'a>(text: &str, guests: &'a [(String, String)]) -> Option<&'a str> {
    let name = text.split_once(':')?.0.trim().to_lowercase();
    if name.split_whitespace().next()? == "speaker" {
        return None;
    }
    let mut fits = guests.iter().filter(|(_, guest)| {
        let guest = guest.trim().to_lowercase();
        guest == name || guest.split_whitespace().next() == Some(name.as_str())
    });
    match (fits.next(), fits.next()) {
        (Some((id, _)), None) => Some(id),
        _ => None,
    }
}

/// Mirrors the tasks of a saved memo (`session_raw_note`) or summary (`enhanced_note`) into
/// `action_items`: unchanged tasks write nothing;
/// otherwise removed tasks are soft-deleted and every current task is upserted.
pub async fn mirror_document_tasks(
    executor: &DbExecutor,
    document_id: &str,
    session_id: &str,
    body: &str,
) -> Result<(), SaveDocumentError> {
    let doc: Value = serde_json::from_str(body)?;
    let tasks = document_tasks(&doc);
    let kind = executor
        .execute(
            "SELECT kind, body FROM session_documents WHERE id = ? AND deleted_at IS NULL".into(),
            vec![json!(document_id)],
        )
        .await?;
    // A mirror that runs late, after the note was saved again (a tick on the page, an edit),
    // has older tasks than the note: leave the rows to the newer save.
    let stored: Option<Value> = kind
        .first()
        .and_then(|row| row["body"].as_str())
        .and_then(|stored| serde_json::from_str(stored).ok());
    if stored.as_ref() != Some(&doc) {
        return Ok(());
    }
    let (source_type, source_id) = match kind.first().and_then(|row| row["kind"].as_str()) {
        Some("note") => ("session_raw_note", session_id),
        Some("summary" | "template_output") => ("enhanced_note", document_id),
        _ => return Ok(()),
    };
    let current = executor
        .execute(
            "SELECT id, source_order, status, text, body_json FROM action_items WHERE source_type = ? AND source_id = ? AND deleted_at IS NULL ORDER BY source_order, id".into(),
            vec![json!(source_type), json!(source_id)],
        )
        .await?;
    let unchanged = current.len() == tasks.len()
        && current.iter().zip(&tasks).all(|(row, task)| {
            row["id"] == task.id.as_str()
                && row["source_order"].as_i64() == Some(task.order)
                && row["status"] == task.status
                && row["text"] == task.text.as_str()
                && row["body_json"] == task.body.as_str()
        });
    if unchanged {
        return Ok(());
    }
    let owner = executor
        .execute(OWNER_SQL.into(), vec![])
        .await?
        .first()
        .and_then(|row| row["user_id"].as_str())
        .map(str::trim)
        .filter(|owner| !owner.is_empty())
        .unwrap_or(DEFAULT_USER_ID)
        .to_owned();
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let retained = json!(
        tasks
            .iter()
            .map(|task| task.id.as_str())
            .collect::<Vec<_>>()
    )
    .to_string();
    let mut statements = vec![statement(
        "UPDATE action_items SET deleted_at = ?, updated_at = ?, updated_by = ? WHERE source_type = ? AND source_id = ? AND deleted_at IS NULL AND id NOT IN (SELECT value FROM json_each(?))".into(),
        vec![json!(now), json!(now), json!(owner), json!(source_type), json!(source_id), json!(retained)],
    )];
    let guests: Vec<(String, String)> = executor
        .execute(
            "SELECT DISTINCT h.id AS id, h.name AS name FROM humans h JOIN session_participants p ON p.human_id = h.id WHERE p.session_id = ? AND p.deleted_at IS NULL AND p.source <> 'excluded' AND h.deleted_at IS NULL".into(),
            vec![json!(session_id)],
        )
        .await?
        .iter()
        .filter_map(|row| Some((row["id"].as_str()?.into(), row["name"].as_str()?.into())))
        .collect();
    // `session_id` stays empty except for `session` sources. A due date
    // set elsewhere is kept: the stored one is carried forward.
    let session_id = if source_type == "session" {
        source_id
    } else {
        ""
    };
    for task in &tasks {
        statements.push(statement(
            "INSERT INTO action_items (id, session_id, source_type, source_id, source_order, assignee_human_id, status, text, body_json, due_at, created_by, updated_by, metadata_json, created_at, updated_at, deleted_at, completed_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, '', ?, ?, '{}', ?, ?, NULL, ?) ON CONFLICT(id) DO UPDATE SET session_id = excluded.session_id, source_type = excluded.source_type, source_id = excluded.source_id, source_order = excluded.source_order, status = excluded.status, text = excluded.text, body_json = excluded.body_json, due_at = CASE WHEN action_items.deleted_at IS NULL THEN action_items.due_at ELSE excluded.due_at END, updated_by = excluded.updated_by, updated_at = excluded.updated_at, deleted_at = NULL, completed_at = CASE WHEN excluded.status = 'done' THEN COALESCE(action_items.completed_at, excluded.completed_at) ELSE NULL END".into(),
            vec![
                json!(task.id),
                json!(session_id),
                json!(source_type),
                json!(source_id),
                json!(task.order),
                json!(named_guest(&task.text, &guests).unwrap_or_default()),
                json!(task.status),
                json!(task.text),
                json!(task.body),
                json!(owner),
                json!(owner),
                json!(now),
                json!(now),
                // When it was done: kept while it stays done, cleared when it is open again.
                if task.status == "done" { json!(now) } else { Value::Null },
            ],
        ));
    }
    executor.execute_transaction(statements).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn item(id: &str, attrs: Value, text: &[&str]) -> Value {
        let mut attrs = attrs;
        attrs["taskId"] = json!(id);
        json!({"type": "taskItem", "attrs": attrs, "content": [{
            "type": "paragraph",
            "content": text.iter().map(|text| json!({"type": "text", "text": text})).collect::<Vec<_>>(),
        }]})
    }

    fn list(tasks: Vec<Value>) -> String {
        json!({"type": "doc", "content": [{"type": "taskList", "content": tasks}]}).to_string()
    }

    #[tokio::test]
    async fn a_save_mirrors_its_tasks_and_never_replaces_a_newer_edit() {
        let db = takeaway_db_core::Db::connect_memory_plain().await.unwrap();
        crate::prepare_schema(&db).await.unwrap();
        sqlx::query("INSERT INTO sessions (id) VALUES ('s')")
            .execute(db.pool())
            .await
            .unwrap();
        let executor = DbExecutor::new(Arc::new(db));
        let unsaved = DocumentBase {
            id: "s",
            session_id: "s",
            body_format: "prosemirror_json",
            body: "",
            updated_at: "",
        };
        let first = list(vec![
            item("a", json!({"status": "todo"}), &["Draft agenda"]),
            item("b", json!({"status": "done"}), &["Book room"]),
        ]);
        let row = save_document(&executor, unsaved, &first, false)
            .await
            .unwrap();
        mirror_document_tasks(&executor, "s", "s", &first)
            .await
            .unwrap();

        let second = list(vec![item(
            "a",
            json!({"status": "done"}),
            &["Draft agenda"],
        )]);
        let base = DocumentBase {
            body: &first,
            updated_at: row["updated_at"].as_str().unwrap(),
            ..unsaved
        };
        save_document(&executor, base, &second, false)
            .await
            .unwrap();
        // The mirror of the save before this one runs late: it must not bring "b" back.
        mirror_document_tasks(&executor, "s", "s", &first)
            .await
            .unwrap();
        mirror_document_tasks(&executor, "s", "s", &second)
            .await
            .unwrap();
        for stale in [base, unsaved] {
            let refused = save_document(&executor, stale, &first, false).await;
            assert!(matches!(refused, Err(SaveDocumentError::Conflict)));
        }
        let rows = executor
            .execute(
                "SELECT id, status FROM action_items WHERE deleted_at IS NULL".into(),
                vec![],
            )
            .await
            .unwrap();
        assert_eq!(rows, [json!({"id": "a", "status": "done"})]);
        let stored = executor
            .execute("SELECT body FROM session_documents".into(), vec![])
            .await
            .unwrap();
        assert_eq!(stored, [json!({"body": second})]);
    }

    #[tokio::test]
    async fn a_new_task_goes_to_the_one_guest_it_names_and_a_hand_choice_stays() {
        let db = takeaway_db_core::Db::connect_memory_plain().await.unwrap();
        crate::prepare_schema(&db).await.unwrap();
        for sql in [
            "INSERT INTO sessions (id) VALUES ('s'), ('empty')",
            "INSERT INTO humans (id, name) VALUES ('ana', 'Ana Perez'), ('bo1', 'Bo Lin'), ('bo2', 'Bo Chan'), ('sp', 'Speaker 1')",
            "INSERT INTO session_participants (id, session_id, human_id) VALUES ('1', 's', 'ana'), ('2', 's', 'bo1'), ('3', 's', 'bo2'), ('4', 's', 'sp')",
            "INSERT INTO session_documents (id, session_id, kind, body) VALUES ('d', 's', 'summary', ''), ('e', 'empty', 'summary', '')",
        ] {
            sqlx::query(sql).execute(db.pool()).await.unwrap();
        }
        let executor = DbExecutor::new(Arc::new(db));
        let save = |document: &'static str, session: &'static str, body: String| {
            let executor = executor.clone();
            async move {
                executor
                    .execute(
                        "UPDATE session_documents SET body = ? WHERE id = ?".into(),
                        vec![json!(body), json!(document)],
                    )
                    .await
                    .unwrap();
                mirror_document_tasks(&executor, document, session, &body)
                    .await
                    .unwrap();
            }
        };
        let task = |id: &str, text: &str| item(id, json!({}), &[text]);
        let tasks = vec![
            task("full", "ana perez: send the draft"),
            task("first", "Ana: call back"),
            task("two", "Bo: book a room"),
            task("none", "Cy: file the form"),
            task("label", "Speaker 1: share notes"),
            task("plain", "Ana will look"),
        ];
        save("d", "s", list(tasks.clone())).await;
        save("e", "empty", list(vec![task("alone", "Ana: wait")])).await;

        let assignees = || async {
            executor
                .execute(
                    "SELECT id, assignee_human_id FROM action_items WHERE assignee_human_id <> '' ORDER BY id".into(),
                    vec![],
                )
                .await
                .unwrap()
                .iter()
                .map(|row| format!("{}={}", row["id"].as_str().unwrap(), row["assignee_human_id"].as_str().unwrap()))
                .collect::<Vec<_>>()
        };
        assert_eq!(assignees().await, ["first=ana", "full=ana"]);

        // Chosen by hand, and cleared by hand: a later save keeps both.
        executor
            .execute(
                "UPDATE action_items SET assignee_human_id = CASE id WHEN 'full' THEN 'bo1' ELSE '' END WHERE id IN ('full', 'first')".into(),
                vec![],
            )
            .await
            .unwrap();
        let mut again = tasks;
        again.push(task("new", "Ana: one more"));
        save("d", "s", list(again)).await;
        assert_eq!(assignees().await, ["full=bo1", "new=ana"]);
    }

    #[test]
    fn task_items_extract_in_document_order() {
        let doc = json!({"type": "doc", "content": [{"type": "taskList", "content": [
            item("a", json!({"status": "in_progress"}), &["Ship ", "beta"]),
            item("b", json!({"status": "pending", "checked": true}), &["Reply"]),
            item("a", json!({}), &["Duplicate"]),
            {"type": "taskItem", "attrs": {"checked": false}, "content": []},
        ]}]});
        let tasks = document_tasks(&doc);
        assert_eq!(tasks.len(), 2);
        assert_eq!(
            (tasks[0].status, tasks[0].text.as_str()),
            ("in_progress", "Ship beta")
        );
        assert_eq!((tasks[1].order, tasks[1].status), (1, "done"));
        // Compared as JSON: only the Mac app's build keeps the order of the keys.
        let body: Value = serde_json::from_str(&tasks[0].body).unwrap();
        assert_eq!(
            body[0]["content"][0],
            json!({"type": "text", "text": "Ship "})
        );
    }
}
