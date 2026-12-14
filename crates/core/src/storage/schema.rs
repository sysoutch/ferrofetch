//! Table layout and the version check that guards it.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension};

use super::{Result, StorageError};

/// Bump when a table changes and add a step to `upgrade`.
pub const SCHEMA_VERSION: u32 = 1;

/// Ids and list/position stay real columns so they can be indexed and
/// ordered; the tagged enums are kept as JSON text because nothing queries
/// inside them. `list`: see `lists::list_code` (Grabber sorts before Downloads).
const CREATE_TABLES: &str = "
CREATE TABLE schema_version (version INTEGER NOT NULL);
CREATE TABLE packages (
    id INTEGER PRIMARY KEY,
    list INTEGER NOT NULL,
    position INTEGER NOT NULL,
    name TEXT NOT NULL,
    save_to TEXT NOT NULL,
    comment TEXT NOT NULL,
    priority TEXT NOT NULL,
    archive_password TEXT,
    auto_extract INTEGER NOT NULL,
    extract_state TEXT NOT NULL,
    added_at INTEGER NOT NULL,
    finish_announced INTEGER NOT NULL DEFAULT 0,
    -- JSON list of the first-part file names of the archives unpacked successfully.
    extracted TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX packages_order ON packages (list, position);
-- The foreign key is deferred so a batch may insert a package and its links
-- in any order; it is checked at commit, and a violation rolls everything back.
CREATE TABLE links (
    id INTEGER PRIMARY KEY,
    package_id INTEGER NOT NULL REFERENCES packages (id)
        ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
    position INTEGER NOT NULL DEFAULT 0,
    url TEXT NOT NULL,
    name TEXT NOT NULL,
    host TEXT NOT NULL,
    size INTEGER,
    state TEXT NOT NULL,
    availability TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    priority TEXT NOT NULL,
    resumable INTEGER,
    checksum TEXT,
    bytes_loaded INTEGER NOT NULL,
    added_at INTEGER NOT NULL,
    finished_at INTEGER,
    comment TEXT NOT NULL,
    pending_intake TEXT
);
CREATE INDEX links_order ON links (package_id, position);
";

/// The stored version, or `None` for a database that has no table yet.
pub fn stored_version(conn: &Connection, path: &Path) -> Result<Option<u32>> {
    let has_table: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_version')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| db_error(path, e))?;
    if !has_table {
        return Ok(None);
    }
    conn.query_row("SELECT version FROM schema_version", [], |r| r.get(0))
        .optional()
        .map_err(|e| db_error(path, e))
}

/// Refuses a newer database before touching anything, creates a fresh one,
/// and upgrades an older one inside one transaction.
pub fn prepare(conn: &mut Connection, path: &Path) -> Result<()> {
    match stored_version(conn, path)? {
        Some(found) if found > SCHEMA_VERSION => Err(StorageError::NewerSchema {
            found,
            known: SCHEMA_VERSION,
        }),
        Some(SCHEMA_VERSION) => Ok(()),
        Some(older) => upgrade(conn, path, older),
        None => {
            let tx = conn.transaction().map_err(|e| db_error(path, e))?;
            tx.execute_batch(CREATE_TABLES).map_err(|e| db_error(path, e))?;
            tx.execute("INSERT INTO schema_version (version) VALUES (?1)", [SCHEMA_VERSION])
                .map_err(|e| db_error(path, e))?;
            tx.commit().map_err(|e| db_error(path, e))
        }
    }
}

/// No older layout has shipped yet; a stored version below 1 can only be a
/// damaged file, so say so rather than guess.
fn upgrade(_conn: &mut Connection, path: &Path, found: u32) -> Result<()> {
    Err(StorageError::Db(format!(
        "{} has unknown schema version {found}",
        path.display()
    )))
}

pub fn db_error(path: &Path, e: rusqlite::Error) -> StorageError {
    StorageError::Db(format!("{}: {e}", path.display()))
}
