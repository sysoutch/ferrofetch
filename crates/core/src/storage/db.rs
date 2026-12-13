//! The store handle: opens the database and runs each change as one transaction.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use ferrofetch_shared::{LinkId, LinkInfo, PackageId, PackageInfo};
use rusqlite::{Connection, TransactionBehavior};

use super::schema::{db_error, prepare};
use super::{lists, Result, StorageError};

const DB_FILE_NAME: &str = "lists.sqlite";
/// Another process holding the file briefly (a backup tool, antivirus) should
/// delay a save, not fail it.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// What changed since the last save. Removals are applied before upserts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChangeSet {
    /// Package and its position inside its own list. Upserting a package
    /// also stores the order of its `links`.
    pub upsert_packages: Vec<(PackageInfo, i64)>,
    pub upsert_links: Vec<LinkInfo>,
    /// Removing a package removes its links too.
    pub remove_packages: Vec<PackageId>,
    pub remove_links: Vec<LinkId>,
}

impl ChangeSet {
    pub fn is_empty(&self) -> bool {
        self.upsert_packages.is_empty()
            && self.upsert_links.is_empty()
            && self.remove_packages.is_empty()
            && self.remove_links.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Package,
    Link,
}

/// A stored row `load` could not decode. It stays in the database untouched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedRow {
    pub kind: RowKind,
    pub id: u64,
    /// Names the column (or the package) that could not be read.
    pub reason: String,
}

/// Everything readable, plus a list of what was not.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loaded {
    pub packages: Vec<PackageInfo>,
    pub links: Vec<LinkInfo>,
    pub skipped: Vec<SkippedRow>,
}

pub struct Store {
    path: PathBuf,
    conn: Mutex<Connection>,
}

impl Store {
    /// Creates `data_dir` if needed and opens `<data_dir>/lists.sqlite`.
    pub fn open(data_dir: &Path) -> Result<Store> {
        fs::create_dir_all(data_dir).map_err(|e| {
            StorageError::Io(format!("cannot create folder {}: {e}", data_dir.display()))
        })?;
        let path = data_dir.join(DB_FILE_NAME);
        let mut conn = Connection::open(&path).map_err(|e| db_error(&path, e))?;
        conn.busy_timeout(BUSY_TIMEOUT).map_err(|e| db_error(&path, e))?;
        // Check the version before any pragma that could rewrite the header
        // of a database this build does not understand.
        prepare(&mut conn, &path)?;
        // WAL keeps a crash mid-write from corrupting the main file and lets
        // readers proceed during a save.
        conn.pragma_update(None, "journal_mode", "WAL").map_err(|e| db_error(&path, e))?;
        // Needed for the cascade that removes a package's links.
        conn.pragma_update(None, "foreign_keys", true).map_err(|e| db_error(&path, e))?;
        Ok(Store { path, conn: Mutex::new(conn) })
    }

    /// Packages ordered by list (Grabber first), then position; links grouped
    /// by package in that order, each group in `PackageInfo.links` order.
    /// A row that cannot be decoded (damaged, or written by a newer build) is
    /// reported in `skipped` and left in place; only an unreadable database fails.
    pub fn load(&self) -> Result<Loaded> {
        let conn = self.conn();
        lists::load(&conn).map_err(|e| self.wrap(e))
    }

    /// Applies the whole change set or none of it.
    pub fn save_batch(&self, changes: &ChangeSet) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| db_error(&self.path, e))?;
        lists::apply(&tx, changes).map_err(|e| self.wrap(e))?;
        // Dropping `tx` on any error above rolls it back.
        tx.commit().map_err(|e| db_error(&self.path, e))
    }

    /// `(next_package_id, next_link_id)`: one more than the highest stored id.
    pub fn next_ids(&self) -> Result<(u64, u64)> {
        let conn = self.conn();
        lists::next_ids(&conn).map_err(|e| self.wrap(e))
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        // A panic elsewhere cannot leave a half-applied change: transactions
        // roll back on drop, so a poisoned lock is still safe to use.
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn wrap(&self, e: lists::ListError) -> StorageError {
        match e {
            lists::ListError::Sql(e) => db_error(&self.path, e),
            lists::ListError::Json(e) => StorageError::Db(format!(
                "{}: stored value is unreadable: {e}",
                self.path.display()
            )),
        }
    }
}
