//! Paper groups (FR-GROUP): a name + description, plus work membership.
//!
//! Groups are an organisational layer only.  They never change `status`,
//! `origin`, retrieval ranking, or the corpus on disk, and they never trigger
//! promote/curate.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::db::{now, open_optional_rw_migrated, record_event};
use crate::error::{fail, not_found, unavailable};
use crate::text;

#[derive(Debug, Clone, Serialize)]
pub struct GroupSummary {
    pub group_id: String,
    pub name: String,
    pub description: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub work_count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupWork {
    pub work_id: String,
    pub title: String,
    pub status: String,
    pub origin: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupDetail {
    pub group_id: String,
    pub name: String,
    pub description: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub works: Vec<GroupWork>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Membership {
    pub group: String,
    pub work_id: String,
    /// false when the work was already a member (idempotent add).
    pub changed: bool,
}

fn group_id_for(name_norm: &str) -> String {
    let mut h = Sha256::new();
    h.update(name_norm.as_bytes());
    let digest = h.finalize();
    let hex: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("g{hex}")
}

fn open(cfg: &Config) -> Result<Connection> {
    open_optional_rw_migrated(&cfg.db_path())?
        .ok_or_else(|| unavailable("catalog not initialized; run `paperlit init`"))
}

/// Resolve a group by exact name (case/width-insensitive) or group_id.
fn resolve(conn: &Connection, ident: &str) -> Result<GroupSummary> {
    let ident = ident.trim();
    if ident.is_empty() {
        return Err(fail(2, "empty group name"));
    }
    let norm = text::normalize(ident);
    conn.query_row(
        "SELECT g.group_id, g.name, g.description, g.created_at, g.updated_at,
                (SELECT count(*) FROM work_groups wg WHERE wg.group_id = g.group_id)
         FROM groups g WHERE g.group_id = ?1 OR g.name_norm = ?2",
        params![ident, norm],
        |r| {
            Ok(GroupSummary {
                group_id: r.get(0)?,
                name: r.get(1)?,
                description: r.get(2)?,
                created_at: r.get(3)?,
                updated_at: r.get(4)?,
                work_count: r.get(5)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| not_found(format!("group {ident:?} not found")))
}

pub fn add(cfg: &Config, name: &str, description: &str) -> Result<GroupSummary> {
    let name = name.trim();
    let description = description.trim();
    if name.is_empty() {
        return Err(fail(2, "group name must not be empty"));
    }
    if description.is_empty() {
        return Err(fail(2, "group description must not be empty"));
    }
    let name_norm = text::normalize(name);
    if name_norm.is_empty() {
        return Err(fail(
            2,
            format!("group name {name:?} has no searchable characters"),
        ));
    }
    let conn = open(cfg)?;
    if let Some(existing) = conn
        .query_row(
            "SELECT group_id FROM groups WHERE name_norm = ?1",
            params![name_norm],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        return Err(fail(
            1,
            format!("group {name:?} already exists ({existing})"),
        ));
    }
    let group_id = group_id_for(&name_norm);
    let ts = now();
    conn.execute(
        "INSERT INTO groups(group_id, name, name_norm, description, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![group_id, name, name_norm, description, ts],
    )?;
    record_event(
        &conn,
        "group-add",
        None,
        &serde_json::json!({ "group_id": group_id, "name": name }),
    )?;
    Ok(GroupSummary {
        group_id,
        name: name.to_string(),
        description: description.to_string(),
        created_at: ts,
        updated_at: ts,
        work_count: 0,
    })
}

pub fn list(cfg: &Config) -> Result<Vec<GroupSummary>> {
    let Some(conn) = open_optional_rw_migrated(&cfg.db_path())? else {
        return Ok(Vec::new());
    };
    list_in(&conn)
}

pub(crate) fn list_in(conn: &Connection) -> Result<Vec<GroupSummary>> {
    let mut stmt = conn.prepare(
        "SELECT g.group_id, g.name, g.description, g.created_at, g.updated_at,
                (SELECT count(*) FROM work_groups wg WHERE wg.group_id = g.group_id)
         FROM groups g ORDER BY g.name_norm",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(GroupSummary {
            group_id: r.get(0)?,
            name: r.get(1)?,
            description: r.get(2)?,
            created_at: r.get(3)?,
            updated_at: r.get(4)?,
            work_count: r.get(5)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn show(cfg: &Config, ident: &str) -> Result<GroupDetail> {
    let conn = open(cfg)?;
    let group = resolve(&conn, ident)?;
    let mut stmt = conn.prepare(
        "SELECT w.work_id, w.title, w.status, w.origin
         FROM work_groups wg JOIN works w ON w.work_id = wg.work_id
         WHERE wg.group_id = ?1 ORDER BY w.title_norm",
    )?;
    let works = stmt
        .query_map(params![group.group_id], |r| {
            Ok(GroupWork {
                work_id: r.get(0)?,
                title: r.get(1)?,
                status: r.get(2)?,
                origin: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(GroupDetail {
        group_id: group.group_id,
        name: group.name,
        description: group.description,
        created_at: group.created_at,
        updated_at: group.updated_at,
        works,
    })
}

/// Delete the group and its memberships.  Works themselves are untouched.
pub fn remove(cfg: &Config, ident: &str) -> Result<GroupSummary> {
    let conn = open(cfg)?;
    let group = resolve(&conn, ident)?;
    conn.execute(
        "DELETE FROM groups WHERE group_id = ?1",
        params![group.group_id],
    )?;
    record_event(
        &conn,
        "group-rm",
        None,
        &serde_json::json!({
            "group_id": group.group_id,
            "name": group.name,
            "members": group.work_count,
        }),
    )?;
    Ok(group)
}

fn ensure_work_assignable(conn: &Connection, work_id: &str) -> Result<()> {
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM works WHERE work_id = ?1",
            params![work_id],
            |r| r.get(0),
        )
        .optional()?;
    match status.as_deref() {
        None => Err(not_found(format!("work {work_id} not found"))),
        Some("archived") => Err(fail(1, format!("work {work_id} is archived"))),
        Some(_) => Ok(()),
    }
}

pub fn add_work(cfg: &Config, ident: &str, work_id: &str) -> Result<Membership> {
    let conn = open(cfg)?;
    let group = resolve(&conn, ident)?;
    ensure_work_assignable(&conn, work_id)?;
    let added = conn.execute(
        "INSERT OR IGNORE INTO work_groups(work_id, group_id, added_at)
         VALUES (?1, ?2, ?3)",
        params![work_id, group.group_id, now()],
    )?;
    if added > 0 {
        record_event(
            &conn,
            "group-add-work",
            Some(work_id),
            &serde_json::json!({ "group_id": group.group_id, "name": group.name }),
        )?;
    }
    Ok(Membership {
        group: group.name,
        work_id: work_id.to_string(),
        changed: added > 0,
    })
}

pub fn remove_work(cfg: &Config, ident: &str, work_id: &str) -> Result<Membership> {
    let conn = open(cfg)?;
    let group = resolve(&conn, ident)?;
    let removed = conn.execute(
        "DELETE FROM work_groups WHERE work_id = ?1 AND group_id = ?2",
        params![work_id, group.group_id],
    )?;
    if removed > 0 {
        record_event(
            &conn,
            "group-remove-work",
            Some(work_id),
            &serde_json::json!({ "group_id": group.group_id, "name": group.name }),
        )?;
    }
    Ok(Membership {
        group: group.name,
        work_id: work_id.to_string(),
        changed: removed > 0,
    })
}

/// Human-readable listing used by `paperlit group list`.
pub fn render_list(groups: &[GroupSummary]) -> String {
    let mut out = String::new();
    for g in groups {
        out.push_str(&format!(
            "{}  {}  ({} works)\n",
            g.group_id, g.name, g.work_count
        ));
        if !g.description.is_empty() {
            out.push_str(&format!("    {}\n", g.description));
        }
    }
    out
}
