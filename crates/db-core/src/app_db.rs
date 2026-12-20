//! How the desktop app opens `app.db`.

use crate::{Db, DbOpenError, DbOpenOptions, DbStorage};

/// The desktop app's pool size.
pub const APP_DB_MAX_CONNECTIONS: u32 = 4;

/// A read-only pool on the same file, for reads that must not wait behind writes. The writer put
/// the database in WAL mode, so readers see each commit and never block it. Writes through it fail.
pub async fn open_app_read_db(
    path: &std::path::Path,
    max_connections: u32,
) -> Result<Db, DbOpenError> {
    Ok(Db::connect_local_read_only_pool(path, max_connections).await?)
}

/// Opens the app database without preparing its schema.
pub async fn open_app_db(storage: DbStorage<'_>, max_connections: u32) -> Result<Db, DbOpenError> {
    Db::open(DbOpenOptions {
        storage,
        journal_mode_wal: true,
        foreign_keys: true,
        max_connections: Some(max_connections),
    })
    .await
}
