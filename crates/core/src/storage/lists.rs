//! SQL for packages and links, and the conversion between rows and shared types.

use ferrofetch_shared::{
    Availability, Checksum, ExtractState, IntakeChoices, LinkId, LinkInfo, LinkState, ListKind,
    PackageId, PackageInfo, Priority,
};
use rusqlite::{params, Connection, Row, Transaction};
use serde::de::DeserializeOwned;
use serde::Serialize;

use super::db::{ChangeSet, Loaded, RowKind, SkippedRow};

/// Why a list operation failed; `Store` adds the database path.
pub enum ListError {
    Sql(rusqlite::Error),
    Json(serde_json::Error),
}

impl From<rusqlite::Error> for ListError {
    fn from(e: rusqlite::Error) -> Self {
        ListError::Sql(e)
    }
}

impl From<serde_json::Error> for ListError {
    fn from(e: serde_json::Error) -> Self {
        ListError::Json(e)
    }
}

type Res<T> = std::result::Result<T, ListError>;

/// Grabber sorts before Downloads, matching how the app lays them out.
const LIST_GRABBER: i64 = 0;
const LIST_DOWNLOADS: i64 = 1;

fn list_code(list: ListKind) -> i64 {
    match list {
        ListKind::Grabber => LIST_GRABBER,
        ListKind::Downloads => LIST_DOWNLOADS,
    }
}

fn list_from_code(code: i64) -> ListKind {
    if code == LIST_GRABBER {
        ListKind::Grabber
    } else {
        ListKind::Downloads
    }
}

fn to_json<T: Serialize>(v: &T) -> Res<String> {
    Ok(serde_json::to_string(v)?)
}

// u64 columns are stored as the same 64 bits in an i64; the cast is lossless
// both ways, it only changes how SQLite sorts values above i64::MAX.
fn to_db(v: u64) -> i64 {
    v as i64
}

fn from_db(v: i64) -> u64 {
    v as u64
}

pub fn apply(tx: &Transaction<'_>, changes: &ChangeSet) -> Res<()> {
    // Removals first so a batch can delete and re-create the same id.
    for id in &changes.remove_links {
        tx.execute("DELETE FROM links WHERE id = ?1", [to_db(id.0)])?;
    }
    // The foreign key cascade deletes the package's links.
    for id in &changes.remove_packages {
        tx.execute("DELETE FROM packages WHERE id = ?1", [to_db(id.0)])?;
    }
    for (package, position) in &changes.upsert_packages {
        upsert_package(tx, package, *position)?;
    }
    for link in &changes.upsert_links {
        upsert_link(tx, link)?;
    }
    // Link order is written last, after every link row of this batch exists.
    for (package, _) in &changes.upsert_packages {
        store_link_order(tx, package)?;
    }
    Ok(())
}

fn upsert_package(tx: &Transaction<'_>, p: &PackageInfo, position: i64) -> Res<()> {
    tx.execute(
        "INSERT INTO packages (id, list, position, name, save_to, comment, priority,
                               archive_password, auto_extract, extract_state, added_at,
                               finish_announced, extracted)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         ON CONFLICT(id) DO UPDATE SET
            list = excluded.list, position = excluded.position, name = excluded.name,
            save_to = excluded.save_to, comment = excluded.comment,
            priority = excluded.priority, archive_password = excluded.archive_password,
            auto_extract = excluded.auto_extract, extract_state = excluded.extract_state,
            added_at = excluded.added_at, finish_announced = excluded.finish_announced,
            extracted = excluded.extracted",
        params![
            to_db(p.id.0),
            list_code(p.list),
            position,
            p.name,
            p.save_to,
            p.comment,
            to_json(&p.priority)?,
            p.archive_password,
            p.auto_extract,
            to_json(&p.extract_state)?,
            p.added_at,
            p.finish_announced,
            to_json(&p.extracted)?,
        ],
    )?;
    Ok(())
}

/// A new link, or one moved to another package, goes after the links its
/// package already has; an update in place keeps its position. A package
/// upsert in the same batch then sets the exact order.
fn upsert_link(tx: &Transaction<'_>, l: &LinkInfo) -> Res<()> {
    tx.execute(
        "INSERT INTO links (id, package_id, position, url, name, host, size, state, availability,
                            enabled, priority, resumable, checksum, bytes_loaded,
                            added_at, finished_at, comment, pending_intake)
         VALUES (?1, ?2,
                 (SELECT COALESCE(MAX(position) + 1, 0) FROM links WHERE package_id = ?2),
                 ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
         ON CONFLICT(id) DO UPDATE SET
            position = CASE WHEN links.package_id = excluded.package_id
                            THEN links.position ELSE excluded.position END,
            package_id = excluded.package_id, url = excluded.url, name = excluded.name,
            host = excluded.host, size = excluded.size, state = excluded.state,
            availability = excluded.availability, enabled = excluded.enabled,
            priority = excluded.priority, resumable = excluded.resumable,
            checksum = excluded.checksum, bytes_loaded = excluded.bytes_loaded,
            added_at = excluded.added_at, finished_at = excluded.finished_at,
            comment = excluded.comment, pending_intake = excluded.pending_intake",
        params![
            to_db(l.id.0),
            to_db(l.package_id.0),
            l.url,
            l.name,
            l.host,
            l.size.map(to_db),
            to_json(&l.state)?,
            to_json(&l.availability)?,
            l.enabled,
            to_json(&l.priority)?,
            l.resumable,
            l.checksum.as_ref().map(to_json).transpose()?,
            to_db(l.bytes_loaded),
            l.added_at,
            l.finished_at,
            l.comment,
            l.pending_intake.as_ref().map(to_json).transpose()?,
        ],
    )?;
    Ok(())
}

/// Writes the package's link order: listed links first, in list order (a
/// listed id that is not stored is ignored), then any other link already
/// stored under the package in its previous relative order. Nothing is
/// deleted here; deletion is always an explicit `remove_links`.
fn store_link_order(tx: &Transaction<'_>, p: &PackageInfo) -> Res<()> {
    let listed: std::collections::HashSet<i64> = p.links.iter().map(|l| to_db(l.0)).collect();
    let stale: Vec<i64> = {
        let mut stmt = tx.prepare_cached(
            "SELECT id FROM links WHERE package_id = ?1 ORDER BY position, id",
        )?;
        let ids = stmt
            .query_map([to_db(p.id.0)], |r| r.get::<_, i64>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        ids.into_iter().filter(|id| !listed.contains(id)).collect()
    };
    let mut stmt =
        tx.prepare_cached("UPDATE links SET package_id = ?1, position = ?2 WHERE id = ?3")?;
    let mut position = 0i64;
    for link in &p.links {
        if stmt.execute(params![to_db(p.id.0), position, to_db(link.0)])? > 0 {
            position += 1;
        }
    }
    for id in stale {
        stmt.execute(params![to_db(p.id.0), position, id])?;
        position += 1;
    }
    Ok(())
}

pub fn next_ids(conn: &Connection) -> Res<(u64, u64)> {
    let max = |table: &str| -> Res<u64> {
        let top: Option<i64> =
            conn.query_row(&format!("SELECT MAX(id) FROM {table}"), [], |r| r.get(0))?;
        Ok(top.map_or(0, from_db) + 1)
    };
    Ok((max("packages")?, max("links")?))
}

pub fn load(conn: &Connection) -> Res<Loaded> {
    let mut out = Loaded::default();
    let mut bad_packages = std::collections::HashSet::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, list, name, save_to, comment, priority, archive_password,
                    auto_extract, extract_state, added_at, finish_announced, extracted
             FROM packages ORDER BY list, position, id",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            match package_from_row(row) {
                Ok(p) => out.packages.push(p),
                Err(reason) => {
                    bad_packages.insert(id);
                    out.skipped.push(SkippedRow { kind: RowKind::Package, id: from_db(id), reason });
                }
            }
        }
    }

    // One pass over all links in (package, position) order, then bucket by
    // package so each package's `links` and the flat list share one order.
    let mut by_package: std::collections::HashMap<PackageId, Vec<LinkInfo>> =
        std::collections::HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, package_id, url, name, host, size, state, availability, enabled,
                    priority, resumable, checksum, bytes_loaded, added_at, finished_at, comment,
                    pending_intake
             FROM links ORDER BY package_id, position, id",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let package_id: i64 = row.get(1)?;
            if bad_packages.contains(&package_id) {
                out.skipped.push(SkippedRow {
                    kind: RowKind::Link,
                    id: from_db(id),
                    reason: format!("its package {} could not be read", from_db(package_id)),
                });
                continue;
            }
            match link_from_row(row) {
                Ok(link) => by_package.entry(link.package_id).or_default().push(link),
                Err(reason) => {
                    out.skipped.push(SkippedRow { kind: RowKind::Link, id: from_db(id), reason })
                }
            }
        }
    }

    for package in &mut out.packages {
        let own = by_package.remove(&package.id).unwrap_or_default();
        package.links = own.iter().map(|l| l.id).collect();
        out.links.extend(own);
    }
    Ok(out)
}

/// Row decoding reports the column that failed, as text for `SkippedRow`.
type RowRes<T> = std::result::Result<T, String>;

fn col<T: rusqlite::types::FromSql>(row: &Row<'_>, index: usize, name: &str) -> RowRes<T> {
    row.get(index).map_err(|e| format!("column {name}: {e}"))
}

fn json_col<T: DeserializeOwned>(row: &Row<'_>, index: usize, name: &str) -> RowRes<T> {
    let text: String = col(row, index, name)?;
    serde_json::from_str(&text).map_err(|e| format!("column {name}: {e}"))
}

fn package_from_row(row: &Row<'_>) -> RowRes<PackageInfo> {
    let extract_state: ExtractState = json_col(row, 8, "extract_state")?;
    Ok(PackageInfo {
        id: PackageId(from_db(col(row, 0, "id")?)),
        list: list_from_code(col(row, 1, "list")?),
        name: col(row, 2, "name")?,
        save_to: col(row, 3, "save_to")?,
        comment: col(row, 4, "comment")?,
        priority: json_col::<Priority>(row, 5, "priority")?,
        archive_password: col(row, 6, "archive_password")?,
        auto_extract: col(row, 7, "auto_extract")?,
        extract_state: settle_extract_state(extract_state),
        links: Vec::new(),
        added_at: col(row, 9, "added_at")?,
        finish_announced: col(row, 10, "finish_announced")?,
        extracted: json_col(row, 11, "extracted")?,
    })
}

/// The paste choices of a link not yet placed; `NULL` for every other link.
fn pending_intake(row: &Row<'_>) -> RowRes<Option<IntakeChoices>> {
    let text: Option<String> = col(row, 16, "pending_intake")?;
    text.map(|t| serde_json::from_str(&t).map_err(|e| format!("column pending_intake: {e}"))).transpose()
}

fn link_from_row(row: &Row<'_>) -> RowRes<LinkInfo> {
    let state: LinkState = json_col(row, 6, "state")?;
    let checksum: Option<String> = col(row, 11, "checksum")?;
    let checksum = checksum
        .map(|c| serde_json::from_str::<Checksum>(&c).map_err(|e| format!("column checksum: {e}")))
        .transpose()?;
    Ok(LinkInfo {
        id: LinkId(from_db(col(row, 0, "id")?)),
        package_id: PackageId(from_db(col(row, 1, "package_id")?)),
        url: col(row, 2, "url")?,
        name: col(row, 3, "name")?,
        host: col(row, 4, "host")?,
        size: col::<Option<i64>>(row, 5, "size")?.map(from_db),
        state: settle_link_state(state),
        availability: json_col::<Availability>(row, 7, "availability")?,
        enabled: col(row, 8, "enabled")?,
        priority: json_col::<Priority>(row, 9, "priority")?,
        resumable: col(row, 10, "resumable")?,
        checksum,
        bytes_loaded: from_db(col(row, 12, "bytes_loaded")?),
        // Live figures describe a transfer that no longer exists after a restart.
        speed_bps: 0,
        eta_secs: None,
        connections: 0,
        added_at: col(row, 13, "added_at")?,
        finished_at: col(row, 14, "finished_at")?,
        comment: col(row, 15, "comment")?,
        pending_intake: pending_intake(row)?,
        scan_progress: None,
    })
}

/// A transfer, check, wait or question cannot survive a restart; the link
/// goes back to the queue and bytes already on disk are kept.
fn settle_link_state(state: LinkState) -> LinkState {
    match state {
        LinkState::Downloading
        | LinkState::Checking
        | LinkState::Waiting { .. }
        | LinkState::NeedsInput { .. } => LinkState::Queued,
        other => other,
    }
}

fn settle_extract_state(state: ExtractState) -> ExtractState {
    match state {
        ExtractState::Extracting { .. } | ExtractState::NeedsPassword { .. } => ExtractState::Idle,
        other => other,
    }
}
