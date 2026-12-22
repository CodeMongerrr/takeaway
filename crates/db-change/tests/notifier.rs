use std::collections::HashSet;
use std::time::Duration;

use db_change::{ChangeNotifier, TableChange};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool};
use tokio::sync::broadcast;

const WAIT: Duration = Duration::from_secs(60);

/// A VFS that records, at the first write to the WAL, how many changes the notifier has already
/// queued for a subscriber. SQLite runs the commit hook before that write and the WAL hook after
/// it, so the recorded count is 0 exactly when a change is published only once the commit is in
/// the WAL, and 1 when it is published from the commit hook.
mod sync_point {
    use std::ffi::{CStr, CString, c_int, c_void};
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::{Mutex, Once, OnceLock};

    use db_change::TableChange;
    use libsqlite3_sys::{
        SQLITE_OK, sqlite3_file, sqlite3_filename, sqlite3_io_methods, sqlite3_vfs,
    };
    use tokio::sync::broadcast;

    pub const VFS: &str = "takeaway-sync-point";

    static INSTALL: Once = Once::new();
    static DEFAULT: OnceLock<usize> = OnceLock::new();
    static ORIGINAL_WRITE: OnceLock<
        unsafe extern "C" fn(*mut sqlite3_file, *const c_void, c_int, i64) -> c_int,
    > = OnceLock::new();
    static ARMED: AtomicBool = AtomicBool::new(false);
    static QUEUED: AtomicIsize = AtomicIsize::new(-1);
    static RECEIVER: Mutex<Option<broadcast::Receiver<TableChange>>> = Mutex::new(None);

    /// Registers [`VFS`] over the default VFS, once per process.
    pub fn install() {
        INSTALL.call_once(|| unsafe {
            let default = libsqlite3_sys::sqlite3_vfs_find(std::ptr::null());
            assert!(!default.is_null(), "SQLite has a default VFS");
            let _ = DEFAULT.set(default as usize);
            let mut vfs: sqlite3_vfs = *default;
            vfs.pNext = std::ptr::null_mut();
            vfs.zName = CString::new(VFS).unwrap().into_raw();
            vfs.xOpen = Some(open);
            let vfs = Box::into_raw(Box::new(vfs));
            assert_eq!(libsqlite3_sys::sqlite3_vfs_register(vfs, 0), SQLITE_OK);
        });
    }

    /// Records how many changes are already queued at the next write to the WAL.
    pub fn arm(receiver: broadcast::Receiver<TableChange>) {
        *RECEIVER.lock().unwrap() = Some(receiver);
        QUEUED.store(-1, Ordering::SeqCst);
        ARMED.store(true, Ordering::SeqCst);
    }

    /// What [`arm`] recorded, or -1 if the WAL was not written since.
    pub fn queued_at_first_wal_write() -> isize {
        QUEUED.load(Ordering::SeqCst)
    }

    unsafe extern "C" fn open(
        vfs: *mut sqlite3_vfs,
        name: sqlite3_filename,
        file: *mut sqlite3_file,
        flags: c_int,
        out_flags: *mut c_int,
    ) -> c_int {
        let default = *DEFAULT.get().unwrap() as *mut sqlite3_vfs;
        // SAFETY: the default VFS is the one this copy came from and is never unregistered.
        let rc = unsafe { ((*default).xOpen.unwrap())(default, name, file, flags, out_flags) };
        if rc != SQLITE_OK {
            return rc;
        }
        let path = unsafe { CStr::from_ptr(name) }.to_string_lossy();
        if path.ends_with("-wal") {
            // SAFETY: a successful open set the file's methods. Only the WAL's write is wrapped,
            // and the table is leaked because the file may outlive this call and its methods
            // must stay valid for the connection's life.
            unsafe {
                let methods = *(*file).pMethods;
                let _ = ORIGINAL_WRITE.set(methods.xWrite.unwrap());
                let mut wrapped: sqlite3_io_methods = methods;
                wrapped.xWrite = Some(write);
                (*file).pMethods = Box::into_raw(Box::new(wrapped));
            }
        }
        let _ = vfs;
        rc
    }

    unsafe extern "C" fn write(
        file: *mut sqlite3_file,
        buffer: *const c_void,
        amount: c_int,
        offset: i64,
    ) -> c_int {
        if ARMED.swap(false, Ordering::SeqCst) {
            let queued = RECEIVER
                .lock()
                .unwrap()
                .as_ref()
                .map_or(0, broadcast::Receiver::len);
            QUEUED.store(queued as isize, Ordering::SeqCst);
        }
        // SAFETY: the file is the one SQLite opened and the arguments are SQLite's.
        unsafe { ORIGINAL_WRITE.get().unwrap()(file, buffer, amount, offset) }
    }
}

async fn database() -> (tempfile::TempDir, SqlitePool, ChangeNotifier) {
    sync_point::install();
    let directory = tempfile::tempdir().unwrap();
    let (notifier, options) = ChangeNotifier::new();
    let pool = options
        .max_connections(4)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(directory.path().join("app.db"))
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .vfs(sync_point::VFS),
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_published_change_is_already_visible_to_another_connection() {
    let (_directory, pool, notifier) = database().await;
    let mut changes = notifier.subscribe();
    let mut reader = pool.acquire().await.unwrap();

    sync_point::arm(notifier.subscribe());
    sqlx::query("INSERT INTO notes (id, body) VALUES ('one', 'x')")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        sync_point::queued_at_first_wal_write(),
        0,
        "nothing is published before the commit is in the WAL"
    );

    let change = next(&mut changes).await;
    assert_eq!(change.table, "notes");
    let visible: i64 = sqlx::query_scalar("SELECT count(*) FROM notes WHERE id = 'one'")
        .fetch_one(&mut *reader)
        .await
        .unwrap();
    assert_eq!(
        visible, 1,
        "a change is published only once another connection can see it"
    );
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
