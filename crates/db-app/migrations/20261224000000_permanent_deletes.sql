-- A meeting or template deleted for good leaves its id and the time, nothing else.
-- Triggers, so an older build or the CLI on the same database records it too.
CREATE TABLE permanent_deletes (
  kind TEXT NOT NULL,
  id TEXT NOT NULL,
  deleted_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  PRIMARY KEY (kind, id)
);

CREATE TRIGGER record_session_delete AFTER DELETE ON sessions BEGIN
  INSERT OR REPLACE INTO permanent_deletes (kind, id) VALUES ('session', OLD.id);
END;

CREATE TRIGGER record_template_delete AFTER DELETE ON templates BEGIN
  INSERT OR REPLACE INTO permanent_deletes (kind, id) VALUES ('template', OLD.id);
END;
