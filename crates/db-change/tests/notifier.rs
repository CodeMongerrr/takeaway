use std::collections::HashSet;
use std::time::Duration;

use db_change::{ChangeNotifier, TableChange};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool};
use tokio::sync::broadcast;

const WAIT: Duration = Duration::from_secs(60);

async fn database() -> (tempfile::TempDir, SqlitePool, ChangeNotifier) {
    let directory = tempfile::tempdir().unwrap();
    let (notifier, options) = ChangeNotifier::new();
    let pool = options
        .max_connections(4)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(directory.path().join("app.db"))
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal),
        )
        .await
        .unwrap();
    sqlx::query("CREATE TABLE notes (id TEXT PRIMARY KEY, body TEXT)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE tags (id TEXT PRIMARY KEY)")
        .execute(&pool)
        .await
        .unwrap();
    (directory, pool, notifier)
}

async fn next(changes: &mut broadcast::Receiver<TableChange>) -> TableChange {
    tokio::time::timeout(WAIT, changes.recv())
        .await
        .expect("a change is published")
        .expect("the notifier stays open")
}

/// The commit of a large row takes long enough after the commit hook that a subscriber reading
/// at once would see the old rows if the change were published from the hook. It must not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_published_change_is_already_visible_to_another_connection() {
    let (_directory, pool, notifier) = database().await;
    let mut changes = notifier.subscribe();

    let writer = pool.clone();
    let insert = tokio::spawn(async move {
        sqlx::query("INSERT INTO notes (id, body) VALUES ('big', ?)")
            .bind("x".repeat(16 * 1024 * 1024))
            .execute(&writer)
            .await
            .unwrap();
    });

    let change = next(&mut changes).await;
    assert_eq!(change.table, "notes");
    let visible: i64 = sqlx::query_scalar("SELECT count(*) FROM notes WHERE id = 'big'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        visible, 1,
        "a change is published only once another connection can see it"
    );
    insert.await.unwrap();
}

#[tokio::test]
async fn a_rollback_publishes_nothing() {
    let (_directory, pool, notifier) = database().await;
    let mut changes = notifier.subscribe();
    let before = notifier.current_seq();

    let mut transaction = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO notes (id, body) VALUES ('rolled', '')")
        .execute(&mut *transaction)
        .await
        .unwrap();
    transaction.rollback().await.unwrap();

    assert_eq!(
        notifier.current_seq(),
        before,
        "a rollback advances nothing"
    );
    assert!(changes.try_recv().is_err(), "a rollback publishes nothing");
}

#[tokio::test]
async fn one_commit_publishes_each_changed_table_once_and_two_commits_twice() {
    let (_directory, pool, notifier) = database().await;
    let mut changes = notifier.subscribe();

    let mut seen = Vec::new();
    let mut transaction = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO notes (id, body) VALUES ('n', '')")
        .execute(&mut *transaction)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tags (id) VALUES ('t')")
        .execute(&mut *transaction)
        .await
        .unwrap();
    transaction.commit().await.unwrap();
    for _ in 0..2 {
        seen.push(next(&mut changes).await);
    }
    let tables: HashSet<_> = seen.iter().map(|change| change.table.as_str()).collect();
    assert_eq!(tables, HashSet::from(["notes", "tags"]));
    assert_eq!(seen[0].seq, seen[1].seq, "one commit has one sequence");

    let first = seen[0].seq;
    sqlx::query("INSERT INTO notes (id, body) VALUES ('n2', '')")
        .execute(&pool)
        .await
        .unwrap();
    let second = next(&mut changes).await;
    assert_eq!(second.table, "notes");
    assert!(second.seq > first, "a second commit has a later sequence");
    assert!(changes.try_recv().is_err(), "nothing is published twice");
}
