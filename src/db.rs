use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};

use crate::model::{AliasRecord, Citation, FileRecord, Kind, Work};
use crate::schema::{CREATE_SQL, GROUPS_SQL, SCHEMA_VERSION, SOURCES_SQL};

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Open (creating if needed) the catalog and apply migrations.
pub fn open_or_create(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating data directory {}", parent.display()))?;
    }
    let conn =
        Connection::open(path).with_context(|| format!("opening catalog {}", path.display()))?;
    configure(&conn)?;
    migrate(&conn)?;
    Ok(conn)
}

/// Open an existing catalog read-only.  Returns None when it does not exist.
/// Read-only commands must not create `-wal`/`-shm` side files.
pub fn open_optional_readonly(path: &Path) -> Result<Option<Connection>> {
    if !path.exists() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("opening catalog {}", path.display()))?;
    configure(&conn)?;
    conn.pragma_update(None, "query_only", "ON")?;
    Ok(Some(conn))
}

/// Open an existing catalog for writing (no create).  Used by `link`/`reindex`.
pub fn open_optional_rw(path: &Path) -> Result<Option<Connection>> {
    if !path.exists() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("opening catalog {}", path.display()))?;
    configure(&conn)?;
    conn.execute_batch("PRAGMA journal_mode = DELETE;")?;
    Ok(Some(conn))
}

/// Open an existing catalog for writing and bring its schema up to date.
/// `group` mutates an existing catalog, so unlike `link` it cannot assume the
/// caller already ran `init`/`ingest`.
pub fn open_optional_rw_migrated(path: &Path) -> Result<Option<Connection>> {
    let Some(conn) = open_optional_rw(path)? else {
        return Ok(None);
    };
    migrate(&conn)?;
    Ok(Some(conn))
}

pub(crate) fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
        params![name],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

fn configure(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(())
}

fn migrate(conn: &Connection) -> Result<()> {
    // Rollback journal keeps read-only commands from creating `-wal`/`-shm`
    // side files; v1 has a single writer and does not need WAL concurrency.
    conn.execute_batch("PRAGMA journal_mode = DELETE;")?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > SCHEMA_VERSION {
        bail!(
            "catalog schema version {version} is newer than supported version {SCHEMA_VERSION}; \
             upgrade paperlit or restore a backup"
        );
    }
    if version == SCHEMA_VERSION {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    if version == 0 {
        conn.execute_batch(CREATE_SQL)?;
    }
    if version < 2 {
        conn.execute_batch(GROUPS_SQL)?;
    }
    if version < 3 {
        conn.execute_batch(SOURCES_SQL)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        conn.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('schema_version', ?1)",
            params![SCHEMA_VERSION.to_string()],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub fn schema_version(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// Rebuild the FTS index from the authoritative tables.  Cheap at v1 scale and
/// keeps the index from drifting after ingest/link.
pub fn rebuild_fts(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM works_fts", [])?;
    let mut stmt = conn.prepare(
        "SELECT w.work_id, w.title, w.year,
                (SELECT group_concat(a.name, ' ') FROM authors a WHERE a.work_id = w.work_id),
                (SELECT group_concat(al.alias, ' ') FROM aliases al WHERE al.work_id = w.work_id)
         FROM works w WHERE w.status <> 'archived'",
    )?;
    let rows = stmt.query_map([], |r| {
        let work_id: String = r.get(0)?;
        let title: String = r.get(1)?;
        let year: Option<i64> = r.get(2)?;
        let authors: Option<String> = r.get(3)?;
        let aliases: Option<String> = r.get(4)?;
        Ok((
            work_id,
            title,
            year,
            authors.unwrap_or_default(),
            aliases.unwrap_or_default(),
        ))
    })?;
    let mut insert = conn.prepare(
        "INSERT INTO works_fts(work_id, title, authors, aliases, year)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for row in rows {
        let (work_id, title, year, authors, aliases) = row?;
        insert.execute(params![
            work_id,
            title,
            authors,
            aliases,
            year.map(|y| y.to_string()).unwrap_or_default()
        ])?;
    }
    Ok(())
}

pub fn load_work(conn: &Connection, work_id: &str) -> Result<Option<Work>> {
    // Read-only commands must also work before a v1/v2 catalog is migrated.
    let extra = if schema_version(conn)? >= 3 {
        "source, source_id, source_url, volume, issue, pages, keywords"
    } else {
        "NULL, NULL, NULL, NULL, NULL, NULL, '[]'"
    };
    let Some(mut work) = conn
        .query_row(
            &format!(
                "SELECT work_id, kind, title, year, venue, doi, arxiv_id, status, origin,
                  abstract, {extra} FROM works WHERE work_id = ?1"
            ),
            params![work_id],
            |r| {
                let origin: String = r.get(8)?;
                let legacy = origin
                    .strip_prefix("remote:")
                    .and_then(|s| s.split_once(':'));
                Ok(Work {
                    work_id: r.get(0)?,
                    kind: Kind::parse(&r.get::<_, String>(1)?).unwrap_or(Kind::Paper),
                    title: r.get(2)?,
                    year: r.get(3)?,
                    venue: r.get(4)?,
                    doi: r.get(5)?,
                    arxiv_id: r.get(6)?,
                    status: r.get(7)?,
                    abstract_text: r.get(9)?,
                    source: r
                        .get::<_, Option<String>>(10)?
                        .unwrap_or_else(|| legacy.map_or("local", |(s, _)| s).to_owned()),
                    source_id: r
                        .get::<_, Option<String>>(11)?
                        .or_else(|| legacy.map(|(_, id)| id.to_owned())),
                    source_url: r.get(12)?,
                    origin,
                    citation: Citation {
                        volume: r.get(13)?,
                        issue: r.get(14)?,
                        pages: r.get(15)?,
                        keywords: serde_json::from_str(&r.get::<_, String>(16)?).map_err(|e| {
                            rusqlite::Error::FromSqlConversionFailure(
                                16,
                                rusqlite::types::Type::Text,
                                Box::new(e),
                            )
                        })?,
                    },
                    authors: vec![],
                    aliases: vec![],
                    files: vec![],
                    groups: vec![],
                })
            },
        )
        .optional()?
    else {
        return Ok(None);
    };

    let mut authors_stmt =
        conn.prepare("SELECT name FROM authors WHERE work_id = ?1 ORDER BY position")?;
    let authors = authors_stmt
        .query_map(params![work_id], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut alias_stmt =
        conn.prepare("SELECT alias, kind FROM aliases WHERE work_id = ?1 ORDER BY alias_norm")?;
    let aliases = alias_stmt
        .query_map(params![work_id], |r| {
            Ok(AliasRecord {
                alias: r.get(0)?,
                kind: r.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut files_stmt = conn.prepare(
        "SELECT file_id, work_id, role, path, sha256, bytes, text_status, text_quality
         FROM files WHERE work_id = ?1 ORDER BY role, CASE WHEN text_quality='regenerated' THEN 0 ELSE 1 END, path",
    )?;
    let files = files_stmt
        .query_map(params![work_id], |r| {
            Ok(FileRecord {
                file_id: r.get(0)?,
                work_id: r.get(1)?,
                role: r.get(2)?,
                path: std::path::PathBuf::from(r.get::<_, String>(3)?),
                sha256: r.get(4)?,
                bytes: r.get(5)?,
                text_status: r.get(6)?,
                text_quality: r.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    // A v1 catalog opened read-only has no `groups` table yet; tolerate it so
    // `find`/`read` keep working until the next `init`/`ingest` migrates.
    let groups = if table_exists(conn, "groups")? {
        let mut groups_stmt = conn.prepare(
            "SELECT g.name FROM work_groups wg
             JOIN groups g ON g.group_id = wg.group_id
             WHERE wg.work_id = ?1 ORDER BY g.name_norm",
        )?;
        let rows = groups_stmt
            .query_map(params![work_id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    } else {
        Vec::new()
    };

    work.authors = authors;
    work.aliases = aliases;
    work.files = files;
    work.groups = groups;
    Ok(Some(work))
}

pub fn work_id_exists(conn: &Connection, work_id: &str) -> Result<bool> {
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM works WHERE work_id = ?1",
        params![work_id],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

pub fn record_event(
    conn: &Connection,
    action: &str,
    work_id: Option<&str>,
    detail: &serde_json::Value,
) -> Result<()> {
    conn.execute(
        "INSERT INTO events(ts, action, work_id, detail_json) VALUES (?1, ?2, ?3, ?4)",
        params![now(), action, work_id, serde_json::to_string(detail)?],
    )?;
    Ok(())
}

pub fn file_id_for_path(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(path.to_string_lossy().as_bytes());
    let digest = h.finalize();
    let hex: String = digest.iter().take(10).map(|b| format!("{b:02x}")).collect();
    format!("f{hex}")
}
