//! Paper groups (FR-GROUP): a name + description, plus work membership.
//!
//! Groups are an organisational layer only.  They never change `status`,
//! `origin`, retrieval ranking, or the corpus on disk, and they never trigger
//! promote/curate.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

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
                (SELECT count(*) FROM work_groups wg JOIN works w ON w.work_id=wg.work_id
                 WHERE wg.group_id=g.group_id AND w.status<>'archived')
         FROM groups g WHERE g.group_id = ?1 OR g.name_norm = ?2
         ORDER BY g.group_id = ?1 DESC LIMIT 1",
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

fn validate(
    conn: &Connection,
    name: &str,
    description: &str,
    editing: Option<&str>,
) -> Result<String> {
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
    if let Some(existing) = conn
        .query_row(
            "SELECT group_id FROM groups WHERE name_norm = ?1 AND group_id IS NOT ?2",
            params![name_norm, editing],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        return Err(fail(
            1,
            format!("group {name:?} already exists ({existing})"),
        ));
    }
    Ok(name_norm)
}

pub fn add(cfg: &Config, name: &str, description: &str) -> Result<GroupSummary> {
    let mut db = open(cfg)?;
    let conn = db.transaction()?;
    let (name, description) = (name.trim(), description.trim());
    let name_norm = validate(&conn, name, description, None)?;
    // Names can be reused after a rename. Keep the existing g + 12 hex ID format
    // without deriving the identity of a new group from a mutable name.
    let group_id: String =
        conn.query_row("SELECT 'g' || lower(hex(randomblob(6)))", [], |r| r.get(0))?;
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
    conn.commit()?;
    Ok(GroupSummary {
        group_id,
        name: name.to_string(),
        description: description.to_string(),
        created_at: ts,
        updated_at: ts,
        work_count: 0,
    })
}

pub(crate) fn update(
    cfg: &Config,
    group: &GroupSummary,
    name: &str,
    description: &str,
) -> Result<()> {
    let mut db = open(cfg)?;
    let tx = db.transaction()?;
    let (name, description) = (name.trim(), description.trim());
    let norm = validate(&tx, name, description, Some(&group.group_id))?;
    let changed = tx.execute(
        "UPDATE groups SET name=?1, name_norm=?2, description=?3, updated_at=?4
         WHERE group_id=?5 AND name=?6 AND description=?7",
        params![
            name,
            norm,
            description,
            now(),
            group.group_id,
            group.name,
            group.description
        ],
    )?;
    anyhow::ensure!(changed == 1, "分组已变动，请按 R 刷新");
    record_event(
        &tx,
        "group-update",
        None,
        &serde_json::json!({
            "group_id":group.group_id,"previous_name":group.name,"name":name,"description":description
        }),
    )?;
    tx.commit()?;
    Ok(())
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
                (SELECT count(*) FROM work_groups wg JOIN works w ON w.work_id=wg.work_id
                 WHERE wg.group_id=g.group_id AND w.status<>'archived')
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
         WHERE wg.group_id = ?1 AND w.status <> 'archived' ORDER BY w.title_norm",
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
    let mut db = open(cfg)?;
    let conn = db.transaction()?;
    let group = resolve(&conn, ident)?;
    delete_group(&conn, &group)?;
    conn.commit()?;
    Ok(group)
}

pub(crate) fn remove_selected(cfg: &Config, selected: &GroupSummary) -> Result<()> {
    let mut db = open(cfg)?;
    let tx = db.transaction()?;
    let current = resolve(&tx, &selected.group_id)?;
    anyhow::ensure!(
        current.group_id == selected.group_id
            && current.name == selected.name
            && current.work_count == selected.work_count,
        "分组已变动，请按 R 刷新后再删除"
    );
    delete_group(&tx, &current)?;
    tx.commit()?;
    Ok(())
}

fn delete_group(conn: &Connection, group: &GroupSummary) -> Result<()> {
    conn.execute(
        "DELETE FROM groups WHERE group_id = ?1",
        params![group.group_id],
    )?;
    record_event(
        conn,
        "group-rm",
        None,
        &serde_json::json!({
            "group_id": group.group_id,
            "name": group.name,
            "members": group.work_count,
        }),
    )?;
    Ok(())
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
