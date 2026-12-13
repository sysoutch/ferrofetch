//! SQL for packages and links, and the conversion between rows and shared types.

use ferrofetch_shared::{
    Availability, Checksum, ExtractState, LinkId, LinkInfo, LinkState, ListKind, PackageId,
    PackageInfo, Priority,
};
use rusqlite::{params, Connection, Row, Transaction};
use serde::de::DeserializeOwned;
use serde::Serialize;

use super::db::ChangeSet;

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

fn from_json<T: DeserializeOwned>(s: &str) -> Res<T> {
    Ok(serde_json::from_str(s)?)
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
                               archive_password, auto_extract, extract_state, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(id) DO UPDATE SET
            list = excluded.list, position = excluded.position, name = excluded.name,
            save_to = excluded.save_to, comment = excluded.comment,
            priority = excluded.priority, archive_password = excluded.archive_password,
            auto_extract = excluded.auto_extract, extract_state = excluded.extract_state,
            added_at = excluded.added_at",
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
        ],
    )?;
    Ok(())
}

/// The link's position is left alone on update: only the owning package's
/// upsert decides order.
fn upsert_link(tx: &Transaction<'_>, l: &LinkInfo) -> Res<()> {
    tx.execute(
        "INSERT INTO links (id, package_id, url, name, host, size, state, availability,
                            enabled, priority, resumable, checksum, bytes_loaded,
                            added_at, finished_at, comment)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
         ON CONFLICT(id) DO UPDATE SET
            package_id = excluded.package_id, url = excluded.url, name = excluded.name,
            host = excluded.host, size = excluded.size, state = excluded.state,
            availability = excluded.availability, enabled = excluded.enabled,
            priority = excluded.priority, resumable = excluded.resumable,
            checksum = excluded.checksum, bytes_loaded = excluded.bytes_loaded,
            added_at = excluded.added_at, finished_at = excluded.finished_at,
            comment = excluded.comment",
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
        ],
    )?;
    Ok(())
}

/// Rewrites the order of the package's links. A listed link that is not
/// stored is skipped (nothing to order); the commit-time foreign key still
/// catches a link row that points at a missing package.
fn store_link_order(tx: &Transaction<'_>, p: &PackageInfo) -> Res<()> {
    let mut stmt =
        tx.prepare_cached("UPDATE links SET package_id = ?1, position = ?2 WHERE id = ?3")?;
    for (index, link) in p.links.iter().enumerate() {
        stmt.execute(params![to_db(p.id.0), index as i64, to_db(link.0)])?;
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

pub fn load(conn: &Connection) -> Res<(Vec<PackageInfo>, Vec<LinkInfo>)> {
    let mut packages = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, list, name, save_to, comment, priority, archive_password,
                    auto_extract, extract_state, added_at
             FROM packages ORDER BY list, position, id",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            packages.push(package_from_row(row)?);
        }
    }

    // One pass over all links in (package, position) order, then bucket by
    // package so each package's `links` and the flat list share one order.
    let mut by_package: std::collections::HashMap<PackageId, Vec<LinkInfo>> =
        std::collections::HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, package_id, url, name, host, size, state, availability, enabled,
                    priority, resumable, checksum, bytes_loaded, added_at, finished_at, comment
             FROM links ORDER BY package_id, position, id",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let link = link_from_row(row)?;
            by_package.entry(link.package_id).or_default().push(link);
        }
    }

    let mut links = Vec::new();
    for package in &mut packages {
        let own = by_package.remove(&package.id).unwrap_or_default();
        package.links = own.iter().map(|l| l.id).collect();
        links.extend(own);
    }
    Ok((packages, links))
}

fn package_from_row(row: &Row<'_>) -> Res<PackageInfo> {
    let extract_state: ExtractState = from_json(&row.get::<_, String>(8)?)?;
    Ok(PackageInfo {
        id: PackageId(from_db(row.get(0)?)),
        list: list_from_code(row.get(1)?),
        name: row.get(2)?,
        save_to: row.get(3)?,
        comment: row.get(4)?,
        priority: from_json::<Priority>(&row.get::<_, String>(5)?)?,
        archive_password: row.get(6)?,
        auto_extract: row.get(7)?,
        extract_state: settle_extract_state(extract_state),
        links: Vec::new(),
        added_at: row.get(9)?,
    })
}

fn link_from_row(row: &Row<'_>) -> Res<LinkInfo> {
    let state: LinkState = from_json(&row.get::<_, String>(6)?)?;
    let checksum: Option<String> = row.get(11)?;
    Ok(LinkInfo {
        id: LinkId(from_db(row.get(0)?)),
        package_id: PackageId(from_db(row.get(1)?)),
        url: row.get(2)?,
        name: row.get(3)?,
        host: row.get(4)?,
        size: row.get::<_, Option<i64>>(5)?.map(from_db),
        state: settle_link_state(state),
        availability: from_json::<Availability>(&row.get::<_, String>(7)?)?,
        enabled: row.get(8)?,
        priority: from_json::<Priority>(&row.get::<_, String>(9)?)?,
        resumable: row.get(10)?,
        checksum: checksum.map(|c| from_json::<Checksum>(&c)).transpose()?,
        bytes_loaded: from_db(row.get(12)?),
        // Live figures describe a transfer that no longer exists after a restart.
        speed_bps: 0,
        eta_secs: None,
        connections: 0,
        added_at: row.get(13)?,
        finished_at: row.get(14)?,
        comment: row.get(15)?,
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
