use std::ffi::{c_char, c_int, c_void};
use std::sync::Arc;

use sqlx::sqlite::SqlitePoolOptions;
use tokio::sync::broadcast;

use sqlx::sqlite::SqliteOperation;

use crate::tracker::{ChangeTracker, HookState};
use crate::{TableChange, TableChangeKind};

/// SQLite's own WAL hook checkpoints once the log holds this many frames; it is what
/// `PRAGMA wal_autocheckpoint` reports until something sets another value.
const DEFAULT_AUTOCHECKPOINT: c_int = 1000;

/// What the WAL hook needs after the commit: the changes to publish and how often to
/// checkpoint now that SQLite's autocheckpointing hook is replaced.
struct WalHook {
    state: Arc<HookState>,
    autocheckpoint: c_int,
}

/// Runs after a WAL commit has been written and its write lock released, the first moment
/// another connection can read the committed rows. It publishes the changes the update hook
/// recorded and does the autocheckpointing that installing a WAL hook turns off.
///
/// # Safety
///
/// Called by SQLite with the arguments registered below on this connection's handle.
unsafe extern "C" fn after_wal_commit(
    arg: *mut c_void,
    db: *mut libsqlite3_sys::sqlite3,
    name: *const c_char,
    frames: c_int,
) -> c_int {
    // SAFETY: `arg` is the `Box<WalHook>` leaked when the hook was installed; it lives as long
    // as the connection, which outlives every call.
    let hook = unsafe { &*arg.cast::<WalHook>() };
    hook.state.flush();
    if hook.autocheckpoint > 0 && frames >= hook.autocheckpoint {
        // SAFETY: `db` and `name` are the connection and database SQLite passed in, and a WAL
        // hook is allowed to checkpoint. The result is SQLite's to report, not ours.
        unsafe {
            libsqlite3_sys::sqlite3_wal_checkpoint_v2(
                db,
                name,
                libsqlite3_sys::SQLITE_CHECKPOINT_PASSIVE,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
        }
    }
    libsqlite3_sys::SQLITE_OK
}

#[derive(Clone, Debug)]
pub struct ChangeNotifier {
    table_change_tx: broadcast::Sender<TableChange>,
    change_tracker: Arc<ChangeTracker>,
}

impl ChangeNotifier {
    pub fn new() -> (Self, SqlitePoolOptions) {
        let (table_change_tx, _) = broadcast::channel(256);
        let change_tracker = Arc::new(ChangeTracker::default());

        let notifier = Self {
            table_change_tx,
            change_tracker,
        };

        let callback_tx = notifier.table_change_tx.clone();
        let callback_tracker = Arc::clone(&notifier.change_tracker);

        let pool_options = SqlitePoolOptions::new().after_connect(move |conn, _| {
            let callback_tx = callback_tx.clone();
            let callback_tracker = Arc::clone(&callback_tracker);

            Box::pin(async move {
                // WAL readers do not wait for a writer, so a change published from the commit
                // hook (which runs before the commit is visible) can be read back as the old
                // rows. Other journal modes take an exclusive lock to commit and readers wait,
                // so there the commit hook is already safe.
                let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
                    .fetch_one(&mut *conn)
                    .await?;
                let wal = journal_mode.eq_ignore_ascii_case("wal");
                let autocheckpoint: c_int = if wal {
                    sqlx::query_scalar("PRAGMA wal_autocheckpoint")
                        .fetch_one(&mut *conn)
                        .await
                        .unwrap_or(DEFAULT_AUTOCHECKPOINT)
                } else {
                    0
                };

                let mut handle = conn.lock_handle().await?;
                let hook_state = Arc::new(HookState::new(callback_tx, callback_tracker));

                let update_state = Arc::clone(&hook_state);
                handle.set_update_hook(move |update| {
                    let kind = match update.operation {
                        SqliteOperation::Insert => TableChangeKind::Insert,
                        SqliteOperation::Update => TableChangeKind::Update,
                        SqliteOperation::Delete => TableChangeKind::Delete,
                        SqliteOperation::Unknown(_) => return,
                    };
                    update_state.record(update.table, kind);
                });

                let commit_state = Arc::clone(&hook_state);
                handle.set_commit_hook(move || {
                    if !wal {
                        commit_state.flush();
                    }
                    true
                });

                let rollback_state = Arc::clone(&hook_state);
                handle.set_rollback_hook(move || {
                    rollback_state.clear();
                });

                if wal {
                    // This replaces SQLite's autocheckpoint hook, so after_wal_commit does that
                    // work itself. A later `PRAGMA wal_autocheckpoint` (or
                    // sqlite3_wal_autocheckpoint) would install SQLite's hook over this one and
                    // silently stop change publishing, so nothing may set it.
                    let hook = Box::new(WalHook {
                        state: Arc::clone(&hook_state),
                        autocheckpoint,
                    });
                    // The hook has no way to free its argument, and it has to stay valid for
                    // the connection's life; one small allocation per pooled connection.
                    let arg = Box::into_raw(hook).cast::<c_void>();
                    // SAFETY: the handle is locked for this call and the hook is installed on
                    // the connection it belongs to.
                    unsafe {
                        libsqlite3_sys::sqlite3_wal_hook(
                            handle.as_raw_handle().as_ptr(),
                            Some(after_wal_commit),
                            arg,
                        );
                    }
                }

                Ok(())
            })
        });

        (notifier, pool_options)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<TableChange> {
        self.table_change_tx.subscribe()
    }

    pub fn current_seq(&self) -> u64 {
        self.change_tracker.current_seq()
    }

    pub fn latest_table_seq(&self, table: &str) -> Option<u64> {
        self.change_tracker.latest_table_seq(table)
    }
}
