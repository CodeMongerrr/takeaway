//! Editor task storage: each saved memo or summary mirrors its task items into `action_items`, which
//! MCP reads.

use std::collections::HashSet;

use desktop_runtime::{
    CancellationToken, DocumentSnapshot, MAX_DOCUMENT_BYTES, Result, RuntimeHandle, ServiceError,
};
use serde_json::{Value, json};
use takeaway_db_execute::TransactionStatement;

const DEFAULT_USER_ID: &str = "00000000-0000-0000-0000-000000000000";

const OWNER_SQL: &str = "SELECT user_id FROM (SELECT owner_user_id AS user_id, updated_at, 0 AS source_priority FROM sessions WHERE owner_user_id <> '' AND deleted_at IS NULL UNION ALL SELECT id AS user_id, updated_at, 1 AS source_priority FROM humans WHERE id = owner_user_id AND id <> '' AND deleted_at IS NULL UNION ALL SELECT owner_user_id AS user_id, updated_at, 2 AS source_priority FROM chat_groups WHERE owner_user_id <> '' AND deleted_at IS NULL) ORDER BY source_priority, updated_at DESC, user_id LIMIT 1";

/// An edit made in the Action items inbox. Text and status are canonicalised into the
/// source task node; assignment lives on `action_items` and is preserved by `sync`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InboxEdit {
    Text(String),
    Done(bool),
    Assignee(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: String,
    pub order: i64,
    pub status: &'static str,
    pub text: String,
    /// The task item's content, as `JSON.stringify(task.body)`.
    pub body: String,
}

fn status(attrs: &Value) -> &'static str {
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

/// Leaves keep their text; inner nodes join children with spaces.
fn node_text(node: &Value) -> String {
    if let Some(text) = node["text"].as_str() {
        return text.to_owned();
    }
    let joined = node["content"]
        .as_array()
        .map(|children| children.iter().map(node_text).collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    joined.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Task items with an id, in document order.
pub fn extract(doc: &Value) -> Vec<Task> {
    fn walk(node: &Value, seen: &mut HashSet<String>, tasks: &mut Vec<Task>) {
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
            tasks.push(Task {
                id: id.to_owned(),
                order: tasks.len() as i64,
                status: status(&node["attrs"]),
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

fn failure(error: impl std::fmt::Display) -> ServiceError {
    ServiceError::Failed(error.to_string().into())
}

fn statement(sql: String, params: Vec<Value>) -> TransactionStatement {
    TransactionStatement {
        sql,
        params,
        expected_rows_affected: None,
    }
}

fn task_node_mut<'a>(node: &'a mut Value, id: &str) -> Option<&'a mut Value> {
    if node["type"] == "taskItem" && node["attrs"]["taskId"].as_str() == Some(id) {
        return Some(node);
    }
    node["content"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .find_map(|child| task_node_mut(child, id))
}

/// Whether a paragraph holds only unmarked text, so replacing it with plain text loses nothing.
fn plain_paragraph(paragraph: &Value) -> bool {
    paragraph["content"].as_array().is_none_or(|inline| {
        inline.iter().all(|node| {
            node["type"] == "text" && node["marks"].as_array().is_none_or(Vec::is_empty)
        })
    })
}

fn edit_task_node(doc: &mut Value, id: &str, edit: &InboxEdit) -> Result<()> {
    let Some(node) = task_node_mut(doc, id) else {
        return Err(ServiceError::Conflict);
    };
    match edit {
        InboxEdit::Text(text) => {
            let rich = node["content"].as_array().is_some_and(|content| {
                content
                    .iter()
                    .find(|child| child["type"] == "paragraph")
                    .is_some_and(|paragraph| !plain_paragraph(paragraph))
            });
            if rich {
                return Err(ServiceError::Unsupported(
                    "The task has rich content; edit it in the note.".into(),
                ));
            }
            if !node["content"].is_array() {
                node["content"] = json!([]);
            }
            let paragraph = node["content"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|child| child["type"] == "paragraph");
            let inline = json!([{"type": "text", "text": text}]);
            if let Some(paragraph) = paragraph {
                paragraph["content"] = inline;
            } else {
                node["content"]
                    .as_array_mut()
                    .unwrap()
                    .insert(0, json!({"type": "paragraph", "content": inline}));
            }
        }
        InboxEdit::Done(done) => {
            if !node["attrs"].is_object() {
                node["attrs"] = json!({});
            }
            node["attrs"]["status"] = json!(if *done { "done" } else { "todo" });
            node["attrs"]["checked"] = json!(done);
        }
        InboxEdit::Assignee(_) => {}
    }
    Ok(())
}

fn update_action_item_sql(edit: &InboxEdit) -> (&'static str, Vec<Value>) {
    match edit {
        InboxEdit::Text(text) => (
            "UPDATE action_items SET text = ?1, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?2 AND deleted_at IS NULL",
            vec![json!(text)],
        ),
        InboxEdit::Done(done) => (
            "UPDATE action_items SET status = ?1, completed_at = CASE WHEN ?1 = 'done' THEN strftime('%Y-%m-%dT%H:%M:%fZ', 'now') ELSE NULL END, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?2 AND deleted_at IS NULL",
            vec![json!(if *done { "done" } else { "todo" })],
        ),
        InboxEdit::Assignee(assignee) => (
            "UPDATE action_items SET assignee_human_id = ?1, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?2 AND deleted_at IS NULL",
            vec![json!(assignee)],
        ),
    }
}

fn map_edit_transaction_error(error: takeaway_db_execute::Error) -> ServiceError {
    match error {
        takeaway_db_execute::Error::UnexpectedRowsAffected { .. } => ServiceError::Conflict,
        error => failure(error),
    }
}

async fn commit_action_item_edit(
    runtime: &RuntimeHandle,
    item_id: String,
    source_type: String,
    source_id: String,
    session_id: String,
    edit: InboxEdit,
) -> Result<()> {
    let (sql, mut params) = update_action_item_sql(&edit);
    let sql = format!(
        "{sql} AND source_type = ?3 AND source_id = ?4 AND EXISTS (SELECT 1 FROM sessions s WHERE s.id = ?5 AND s.deleted_at IS NULL AND (s.locked = 0 OR s.id IN (SELECT value FROM json_each(?6))))"
    );
    params.push(json!(item_id));
    params.push(json!(source_type));
    params.push(json!(source_id));
    params.push(json!(session_id));
    let reply = runtime.submit(move |services| async move {
        let (_permit, open) = crate::meeting::access::write_access(&session_id);
        params.push(open);
        services
            .executor
            .execute_transaction(vec![TransactionStatement {
                sql,
                params,
                expected_rows_affected: Some(1),
            }])
            .await
            .map(|_| ())
            .map_err(map_edit_transaction_error)
    })?;
    reply.receive().await
}

async fn commit_document_task_edit(
    runtime: &RuntimeHandle,
    snapshot: DocumentSnapshot,
    body: String,
    task: Task,
    item_id: String,
    source_type: String,
    source_id: String,
) -> Result<()> {
    if body.len() > MAX_DOCUMENT_BYTES {
        return Err(ServiceError::Unsupported(
            "Document exceeds the 16 MiB save limit; original preserved.".into(),
        ));
    }
    if !matches!(
        snapshot.body_format.as_ref(),
        "prosemirror_json" | "markdown"
    ) {
        return Err(ServiceError::Unsupported(
            "Document format is read-only.".into(),
        ));
    }
    if serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|document| {
            document
                .get("type")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .as_deref()
        != Some("doc")
    {
        return Err(ServiceError::Unsupported(
            "Expected a ProseMirror doc root.".into(),
        ));
    }
    let document_id = snapshot.id.0.to_string();
    let session_id = snapshot.session_id.0.to_string();
    let base_body = snapshot.body.to_string();
    let body_format = snapshot.body_format.to_string();
    let updated_at = snapshot.updated_at.to_string();
    let reply = runtime.submit(move |services| async move {
        // Revealed locked notes hold a short-lived permit until both writes commit. Durable
        // lock changes are checked by the document CAS inside the same immediate transaction.
        let (_permit, open) = crate::meeting::access::write_access(&session_id);
        let statements = vec![
            TransactionStatement {
                sql: "UPDATE session_documents SET body = ?1, body_format = 'prosemirror_json', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id = ?2 AND session_id = ?3 AND body = ?4 AND body_format = ?5 AND updated_at = ?6 AND deleted_at IS NULL AND EXISTS (SELECT 1 FROM sessions s WHERE s.id = session_documents.session_id AND s.id = ?7 AND s.deleted_at IS NULL AND (s.locked = 0 OR s.id IN (SELECT value FROM json_each(?8))))".into(),
                params: vec![
                    json!(body),
                    json!(document_id),
                    json!(session_id),
                    json!(base_body),
                    json!(body_format),
                    json!(updated_at),
                    json!(snapshot.session_id.0.to_string()),
                    open,
                ],
                expected_rows_affected: Some(1),
            },
            TransactionStatement {
                sql: "UPDATE action_items SET text = ?1, body_json = ?2, status = ?3, completed_at = CASE WHEN ?3 IN ('done', 'completed') THEN COALESCE(completed_at, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')) ELSE NULL END, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?4 AND source_type = ?5 AND source_id = ?6 AND deleted_at IS NULL".into(),
                params: vec![
                    json!(task.text),
                    json!(task.body),
                    json!(task.status),
                    json!(item_id),
                    json!(source_type),
                    json!(source_id),
                ],
                expected_rows_affected: Some(1),
            },
        ];
        services
            .executor
            .execute_transaction(statements)
            .await
            .map_err(map_edit_transaction_error)?;
        services.observe_document(&snapshot.id, &snapshot.session_id);
        Ok(())
    })?;
    reply.receive().await
}

/// Applies an inbox edit after rechecking the source meeting's current access and lock state.
/// Text and done update the canonical task node in the source memo or summary (through the
/// normal document CAS), then update the mirrored `action_items` row. A document-backed item
/// whose source document/task node is missing returns a recoverable conflict rather than
/// silently editing only the mirror. Assignment is an inbox-owned field preserved by `sync`.
pub async fn apply_inbox_edit(
    runtime: &RuntimeHandle,
    item_id: String,
    edit: InboxEdit,
) -> Result<()> {
    let rows = runtime
        .read(CancellationToken::new(), {
            let id = item_id.clone();
            move |services| async move {
                let rows = services
                    .executor
                    .execute(
                        "SELECT a.source_type, a.source_id, COALESCE(NULLIF(CASE WHEN a.source_type = 'session_raw_note' THEN a.source_id END, ''), NULLIF(CASE WHEN a.source_type = 'enhanced_note' THEN (SELECT sd.session_id FROM session_documents sd WHERE sd.id = a.source_id AND sd.deleted_at IS NULL) END, ''), NULLIF(a.session_id, ''), NULLIF(a.source_id, '')) AS resolved_session FROM action_items a WHERE a.id = ? AND a.deleted_at IS NULL LIMIT 1"
                            .into(),
                        vec![json!(id)],
                    )
                    .await
                    .map_err(failure)?;
                let row = rows.into_iter().next().ok_or_else(|| failure("Action item not found."))?;
                let resolved_session = row["resolved_session"]
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                let open = crate::meeting::access::param();
                match takeaway_agent_access::readable(
                    services.db.pool(),
                    &resolved_session,
                    open.as_str().unwrap_or("[]"),
                )
                .await
                {
                    Ok(()) => {}
                    Err(takeaway_agent_access::Error::NotFound(_)) => {
                        return Err(ServiceError::Conflict);
                    }
                    Err(error) => return Err(failure(error)),
                }
                Ok(row)
            }
        })?
        .receive()
        .await?;
    let source_type = rows["source_type"].as_str().unwrap_or_default().to_owned();
    let source_id = rows["source_id"].as_str().unwrap_or_default().to_owned();
    let session_id = rows["resolved_session"]
        .as_str()
        .unwrap_or_default()
        .to_owned();

    if matches!(edit, InboxEdit::Assignee(_)) {
        return commit_action_item_edit(runtime, item_id, source_type, source_id, session_id, edit)
            .await;
    }

    let document_backed = matches!(source_type.as_str(), "session_raw_note" | "enhanced_note");
    if document_backed {
        let snapshot = match source_type.as_str() {
            "enhanced_note" => {
                let id = source_id.clone();
                runtime
                    .read(CancellationToken::new(), move |services| async move {
                        let rows = services
                            .executor
                            .execute(
                                "SELECT id, session_id, body_format, body, updated_at FROM session_documents WHERE id = ? AND deleted_at IS NULL LIMIT 1"
                                    .into(),
                                vec![json!(id)],
                            )
                            .await
                            .map_err(failure)?;
                        Ok(rows.into_iter().next())
                    })?
                    .receive()
                    .await?
            }
            "session_raw_note" => {
                let session = source_id.clone();
                runtime
                    .read(CancellationToken::new(), move |services| async move {
                        let rows = services
                            .executor
                            .execute(
                                "SELECT id, session_id, body_format, body, updated_at FROM session_documents WHERE session_id = ? AND kind = 'note' AND deleted_at IS NULL ORDER BY id = session_id DESC, created_at, id LIMIT 1"
                                    .into(),
                                vec![json!(session)],
                            )
                            .await
                            .map_err(failure)?;
                        Ok(rows.into_iter().next())
                    })?
                    .receive()
                    .await?
            }
            _ => None,
        };
        let Some(row) = snapshot else {
            return Err(ServiceError::Conflict);
        };
        let snapshot: DocumentSnapshot = serde_json::from_value(row).map_err(failure)?;
        let mut doc: Value =
            serde_json::from_str(snapshot.body.as_ref()).map_err(|_| ServiceError::Conflict)?;
        edit_task_node(&mut doc, &item_id, &edit)?;
        let task = extract(&doc)
            .into_iter()
            .find(|task| task.id == item_id)
            .ok_or(ServiceError::Conflict)?;
        let new_body = serde_json::to_string(&doc).map_err(failure)?;
        return commit_document_task_edit(
            runtime,
            snapshot,
            new_body,
            task,
            item_id,
            source_type,
            source_id,
        )
        .await;
    }

    commit_action_item_edit(runtime, item_id, source_type, source_id, session_id, edit).await
}

/// Mirrors the tasks of a saved memo (`session_raw_note`) or summary (`enhanced_note`) into
/// `action_items`: unchanged tasks write nothing;
/// otherwise removed tasks are soft-deleted and every current task is upserted.
pub fn sync(runtime: &RuntimeHandle, saved: &DocumentSnapshot, body: &str) -> Result<()> {
    let doc: Value = serde_json::from_str(body).map_err(failure)?;
    let tasks = extract(&doc);
    let document = saved.id.0.to_string();
    let session = saved.session_id.0.to_string();
    let reply = runtime.submit(move |services| async move {
        let executor = &services.executor;
        let kind = executor
            .execute(
                "SELECT kind FROM session_documents WHERE id = ? AND deleted_at IS NULL".into(),
                vec![json!(document)],
            )
            .await
            .map_err(failure)?;
        let (source_type, source_id) = match kind.first().and_then(|row| row["kind"].as_str()) {
            Some("note") => ("session_raw_note", session),
            Some("summary" | "template_output") => ("enhanced_note", document),
            _ => return Ok(()),
        };
        let current = executor
            .execute(
                "SELECT id, source_order, status, text, body_json FROM action_items WHERE source_type = ? AND source_id = ? AND deleted_at IS NULL ORDER BY source_order, id".into(),
                vec![json!(source_type), json!(source_id)],
            )
            .await
            .map_err(failure)?;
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
            .await
            .map_err(failure)?
            .first()
            .and_then(|row| row["user_id"].as_str())
            .map(str::trim)
            .filter(|owner| !owner.is_empty())
            .unwrap_or(DEFAULT_USER_ID)
            .to_owned();
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let retained = json!(tasks.iter().map(|task| task.id.as_str()).collect::<Vec<_>>()).to_string();
        let mut statements = vec![statement(
            "UPDATE action_items SET deleted_at = ?, updated_at = ?, updated_by = ? WHERE source_type = ? AND source_id = ? AND deleted_at IS NULL AND id NOT IN (SELECT value FROM json_each(?))".into(),
            vec![json!(now), json!(now), json!(owner), json!(source_type), json!(source_id), json!(retained)],
        )];
        // `session_id` stays empty except for `session` sources. A due date
        // set elsewhere is kept: the stored one is carried forward.
        let session_id = if source_type == "session" { source_id.as_str() } else { "" };
        for task in &tasks {
            statements.push(statement(
                "INSERT INTO action_items (id, session_id, source_type, source_id, source_order, assignee_human_id, status, text, body_json, due_at, created_by, updated_by, metadata_json, created_at, updated_at, deleted_at) VALUES (?, ?, ?, ?, ?, '', ?, ?, ?, '', ?, ?, '{}', ?, ?, NULL) ON CONFLICT(id) DO UPDATE SET session_id = excluded.session_id, source_type = excluded.source_type, source_id = excluded.source_id, source_order = excluded.source_order, status = excluded.status, text = excluded.text, body_json = excluded.body_json, due_at = CASE WHEN action_items.deleted_at IS NULL THEN action_items.due_at ELSE excluded.due_at END, updated_by = excluded.updated_by, updated_at = excluded.updated_at, deleted_at = NULL".into(),
                vec![
                    json!(task.id),
                    json!(session_id),
                    json!(source_type),
                    json!(source_id),
                    json!(task.order),
                    json!(task.status),
                    json!(task.text),
                    json!(task.body),
                    json!(owner),
                    json!(owner),
                    json!(now),
                    json!(now),
                ],
            ));
        }
        executor
            .execute_transaction(statements)
            .await
            .map(|_| ())
            .map_err(failure)
    })?;
    futures::executor::block_on(reply.receive())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{document::Document, persistence::SaveJournal};
    use desktop_runtime::Profile;
    use futures::executor::block_on;

    fn item(id: &str, attrs: Value, text: &[&str]) -> Value {
        let mut attrs = attrs;
        attrs["taskId"] = json!(id);
        attrs["taskItemId"] = json!(format!("{id}-item"));
        json!({"type": "taskItem", "attrs": attrs, "content": [{
            "type": "paragraph",
            "content": text.iter().map(|text| json!({"type": "text", "text": text})).collect::<Vec<_>>(),
        }]})
    }

    #[test]
    fn task_items_extract_in_document_order() {
        let doc = json!({"type": "doc", "content": [{"type": "taskList", "content": [
            item("a", json!({"status": "in_progress"}), &["Ship ", "beta"]),
            item("b", json!({"status": "pending", "checked": true}), &["Reply"]),
            item("a", json!({}), &["Duplicate"]),
            {"type": "taskItem", "attrs": {"checked": false}, "content": []},
        ]}]});
        let tasks = extract(&doc);
        assert_eq!(tasks.len(), 2);
        assert_eq!(
            (tasks[0].status, tasks[0].text.as_str()),
            ("in_progress", "Ship beta")
        );
        assert_eq!((tasks[1].order, tasks[1].status), (1, "done"));
        assert!(
            tasks[0]
                .body
                .starts_with(r#"[{"type":"paragraph","content":[{"type":"text","text":"Ship "#)
        );
    }

    #[test]
    fn saving_a_memo_mirrors_its_tasks_into_action_items() {
        let directory = tempfile::tempdir().unwrap();
        let (runtime, ready) = RuntimeHandle::start(Profile {
            database: directory.path().join("tasks.db"),
        })
        .unwrap();
        block_on(ready.receive()).unwrap();
        let session = block_on(runtime.create_note("fixture".into()).unwrap().receive()).unwrap();
        let id = session.summary.id.0.to_string();
        let (journal, _events) =
            block_on(SaveJournal::start(runtime.clone(), session.note.unwrap())).unwrap();
        let save = |revision: u64, items: Vec<Value>| {
            let doc = json!({"type": "doc", "content": [{"type": "taskList", "content": items}]});
            journal.publish(revision, Document::parse(doc.to_string().into()).unwrap());
            block_on(journal.flush(revision)).unwrap().unwrap();
        };
        let rows = || {
            block_on(
                runtime
                    .submit(|services| async move {
                        services
                            .executor
                            .execute("SELECT id, source_type, source_id, session_id, status, text, updated_at, deleted_at IS NOT NULL AS deleted FROM action_items ORDER BY id".into(), vec![])
                            .await
                            .map_err(failure)
                    })
                    .unwrap()
                    .receive(),
            )
            .unwrap()
        };
        save(
            1,
            vec![
                item("t1", json!({"status": "todo"}), &["Draft agenda"]),
                item("t2", json!({"status": "done"}), &["Book room"]),
            ],
        );
        let first = rows();
        assert_eq!(first.len(), 2);
        assert_eq!(first[0]["source_type"], "session_raw_note");
        assert_eq!(first[0]["source_id"], id.as_str());
        assert_eq!(first[0]["session_id"], "");
        assert_eq!(
            (&first[1]["status"], &first[1]["text"]),
            (&json!("done"), &json!("Book room"))
        );
        // Typing elsewhere in the note does not rewrite unchanged tasks.
        save(
            2,
            vec![
                item("t1", json!({"status": "todo"}), &["Draft agenda"]),
                item("t2", json!({"status": "done"}), &["Book room"]),
            ],
        );
        assert_eq!(rows()[0]["updated_at"], first[0]["updated_at"]);
        save(
            3,
            vec![item("t1", json!({"status": "done"}), &["Draft agenda"])],
        );
        let last = rows();
        assert_eq!(
            (&last[0]["status"], &last[0]["deleted"]),
            (&json!("done"), &json!(0))
        );
        assert_eq!(last[1]["deleted"], 1);
        drop(journal);
        block_on(runtime.shutdown()).unwrap();
    }

    #[test]
    fn inbox_edit_conflicts_if_its_meeting_locks_after_the_snapshot_read() {
        let directory = tempfile::tempdir().unwrap();
        let (runtime, ready) = RuntimeHandle::start(Profile {
            database: directory.path().join("locked-task-edit.db"),
        })
        .unwrap();
        block_on(ready.receive()).unwrap();
        let session_id = format!("session-{}", uuid::Uuid::new_v4());
        let document_id = format!("document-{}", uuid::Uuid::new_v4());
        let body = json!({"type":"doc","content":[{"type":"taskList","content":[
            item("task-1", json!({"status":"todo"}), &["Original text"])
        ]}]})
        .to_string();
        block_on(
            runtime
                .submit({
                    let session_id = session_id.clone();
                    let document_id = document_id.clone();
                    let body = body.clone();
                    move |services| async move {
                        services
                            .executor
                            .execute_transaction(vec![
                                TransactionStatement {
                                    sql: "INSERT INTO sessions (id, title, locked) VALUES (?, 'Fixture', 0)".into(),
                                    params: vec![json!(session_id)],
                                    expected_rows_affected: Some(1),
                                },
                                TransactionStatement {
                                    sql: "INSERT INTO session_documents (id, session_id, body) VALUES (?, ?, ?)".into(),
                                    params: vec![json!(document_id), json!(session_id), json!(body)],
                                    expected_rows_affected: Some(1),
                                },
                                TransactionStatement {
                                    sql: "INSERT INTO action_items (id, source_type, source_id, text, body_json) VALUES ('task-1', 'session_raw_note', ?, 'Original text', '[]')".into(),
                                    params: vec![json!(session_id)],
                                    expected_rows_affected: Some(1),
                                },
                            ])
                            .await
                            .map(|_| ())
                            .map_err(failure)
                    }
                })
                .unwrap()
                .receive(),
        )
        .unwrap();

        let snapshot = block_on(
            runtime
                .load_document(document_id.clone().into(), None, CancellationToken::new())
                .unwrap()
                .receive(),
        )
        .unwrap()
        .unwrap();
        let mut edited: Value = serde_json::from_str(&snapshot.body).unwrap();
        edit_task_node(
            &mut edited,
            "task-1",
            &InboxEdit::Text("Edited text".into()),
        )
        .unwrap();
        let task = extract(&edited).pop().unwrap();
        let edited = serde_json::to_string(&edited).unwrap();

        block_on(
            runtime
                .submit({
                    let session_id = session_id.clone();
                    move |services| async move {
                        services
                            .executor
                            .execute(
                                "UPDATE sessions SET locked = 1 WHERE id = ?".into(),
                                vec![json!(session_id)],
                            )
                            .await
                            .map(|_| ())
                            .map_err(failure)
                    }
                })
                .unwrap()
                .receive(),
        )
        .unwrap();

        assert!(matches!(
            block_on(commit_document_task_edit(
                &runtime,
                snapshot,
                edited,
                task,
                "task-1".into(),
                "session_raw_note".into(),
                session_id.clone(),
            )),
            Err(ServiceError::Conflict)
        ));

        let rows = block_on(
            runtime
                .submit({
                    let session_id = session_id.clone();
                    let document_id = document_id.clone();
                    move |services| async move {
                        let docs = services
                            .executor
                            .execute(
                                "SELECT body FROM session_documents WHERE id = ?".into(),
                                vec![json!(document_id)],
                            )
                            .await
                            .map_err(failure)?;
                        let task = services
                            .executor
                            .execute(
                                "SELECT text FROM action_items WHERE id = 'task-1' AND source_id = ?".into(),
                                vec![json!(session_id)],
                            )
                            .await
                            .map_err(failure)?;
                        Ok((docs, task))
                    }
                })
                .unwrap()
                .receive(),
        )
        .unwrap();
        assert_eq!(rows.0[0]["body"], body);
        assert_eq!(rows.1[0]["text"], "Original text");
        block_on(runtime.shutdown()).unwrap();
    }

    fn runtime(directory: &tempfile::TempDir) -> RuntimeHandle {
        let (runtime, ready) = RuntimeHandle::start(Profile {
            database: directory.path().join("tasks.db"),
        })
        .unwrap();
        block_on(ready.receive()).unwrap();
        runtime
    }

    fn run(runtime: &RuntimeHandle, sql: &str, params: Vec<Value>) -> Vec<Value> {
        let sql = sql.to_owned();
        block_on(
            runtime
                .submit(move |services| async move {
                    services
                        .executor
                        .execute(sql, params)
                        .await
                        .map_err(failure)
                })
                .unwrap()
                .receive(),
        )
        .unwrap()
    }

    /// A meeting whose memo holds one task with the given first paragraph, mirrored into
    /// `action_items`. Returns the meeting and task ids.
    fn memo_with_task(runtime: &RuntimeHandle, paragraph: Value) -> (String, String) {
        let session = format!("session-{}", uuid::Uuid::new_v4());
        let id = format!("task-{}", uuid::Uuid::new_v4());
        let body = json!({"type": "doc", "content": [{"type": "taskList", "content": [{
            "type": "taskItem",
            "attrs": {"taskId": id, "status": "todo"},
            "content": [{"type": "paragraph", "content": paragraph}],
        }]}]});
        let task = extract(&body).pop().unwrap();
        run(
            runtime,
            "INSERT INTO sessions (id, title, locked) VALUES (?, 'Fixture', 0)",
            vec![json!(session)],
        );
        run(
            runtime,
            "INSERT INTO session_documents (id, session_id, kind, body) VALUES (?, ?, 'note', ?)",
            vec![
                json!(format!("doc-{session}")),
                json!(session),
                json!(body.to_string()),
            ],
        );
        run(
            runtime,
            "INSERT INTO action_items (id, source_type, source_id, text, body_json) VALUES (?, 'session_raw_note', ?, ?, ?)",
            vec![
                json!(id),
                json!(session),
                json!(task.text),
                json!(task.body),
            ],
        );
        (session, id)
    }

    #[test]
    fn an_inbox_text_edit_never_flattens_a_mention_in_the_note() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = runtime(&directory);
        let rich = json!([
            {"type": "text", "text": "Send deck to "},
            {"type": "mention", "attrs": {"id": "h-1", "label": "Ada"}},
        ]);
        let (session, task) = memo_with_task(&runtime, rich);
        let before = run(
            &runtime,
            "SELECT body FROM session_documents WHERE session_id = ?",
            vec![json!(session)],
        );
        let result = block_on(apply_inbox_edit(
            &runtime,
            task.clone(),
            InboxEdit::Text("Send deck to Ada".into()),
        ));
        assert!(
            matches!(result, Err(ServiceError::Unsupported(_))),
            "{result:?}"
        );
        let after = run(
            &runtime,
            "SELECT body FROM session_documents WHERE session_id = ?",
            vec![json!(session)],
        );
        assert_eq!(before, after);
        assert!(after[0]["body"].as_str().unwrap().contains("\"mention\""));
        block_on(runtime.shutdown()).unwrap();
    }
}
