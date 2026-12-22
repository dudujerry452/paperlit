//! Attachment classification and user-attachment CRUD.
//!
//! Official attachments are owned by paperlit's fetch/generation pipelines:
//! PDF pull (remote PDF), Markdown pull (remote report Markdown), and
//! Markdown generation (local PDF conversion / regenerated versions).  All
//! other files are user-imported attachments and are never rebuilt after
//! deletion.  Deleting any attachment only unlinks the catalog row; files on
//! disk and version history files are preserved.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, OptionalExtension};

use crate::{
    config::{self, Config},
    db::{self, file_id_for_path, load_work, now, record_event},
    metadata::sha256_file,
    model::{FileRecord, Kind, Work},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AttachmentKind {
    PdfPull,
    MdPull,
    MdGenerated,
    User,
}

impl AttachmentKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::PdfPull => "PDF pull",
            Self::MdPull => "Markdown pull",
            Self::MdGenerated => "Markdown generation",
            Self::User => "用户附件",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::PdfPull => "pdf-pull",
            Self::MdPull => "md-pull",
            Self::MdGenerated => "md-generated",
            Self::User => "user",
        }
    }

    pub fn is_official(self) -> bool {
        self != Self::User
    }
}

#[derive(Clone, Debug)]
pub struct Slot {
    pub kind: AttachmentKind,
    pub file: Option<FileRecord>,
}

impl Slot {
    pub fn is_missing(&self) -> bool {
        self.file.is_none()
    }
}

/// Existing attachments are classified from their role and where paperlit
/// stored them.  Official files live under data_dir/remote or data_dir/text;
/// user files keep their original external path.  New user files are linked
/// in place, so they never enter those managed directories by accident.
pub fn kind_of(cfg: &Config, file: &FileRecord) -> AttachmentKind {
    if file.role == "remote-report" {
        return AttachmentKind::MdPull;
    }
    if file.role == "md"
        && (file.text_quality.as_deref() == Some("regenerated")
            || file.path.starts_with(cfg.data_dir.join("text")))
    {
        return AttachmentKind::MdGenerated;
    }
    if file.role == "pdf" && file.path.starts_with(cfg.data_dir.join("remote")) {
        return AttachmentKind::PdfPull;
    }
    AttachmentKind::User
}

/// Build the panel list: official slots first (including a missing placeholder
/// when a slot is absent), then user attachments.  Note works have no official
/// paper attachment slots.
pub fn slots(cfg: &Config, work: &Work) -> Vec<Slot> {
    let mut slots: Vec<Slot> = work
        .files
        .iter()
        .map(|file| Slot {
            kind: kind_of(cfg, file),
            file: Some(file.clone()),
        })
        .collect();
    slots.sort_by_key(|slot| {
        let kind = match slot.kind {
            AttachmentKind::PdfPull => 0,
            AttachmentKind::MdPull => 1,
            AttachmentKind::MdGenerated => 2,
            AttachmentKind::User => 3,
        };
        let role_rank = slot
            .file
            .as_ref()
            .map(|f| match f.role.as_str() {
                "pdf" => 0,
                "md" | "remote-report" => 1,
                "note" => 2,
                "figure" => 3,
                _ => 4,
            })
            .unwrap_or(9);
        let file_priority = slot.file.as_ref().map(crate::read::priority).unwrap_or((
            true,
            true,
            9,
            true,
            std::cmp::Reverse(0),
        ));
        (
            kind,
            role_rank,
            file_priority,
            slot.file.as_ref().map(|f| f.path.clone()),
        )
    });
    if work.kind == Kind::Paper {
        for kind in [
            AttachmentKind::PdfPull,
            AttachmentKind::MdPull,
            AttachmentKind::MdGenerated,
        ] {
            if !slots.iter().any(|slot| slot.kind == kind) {
                slots.push(Slot { kind, file: None });
            }
        }
        slots.sort_by_key(|slot| match slot.kind {
            AttachmentKind::PdfPull => 0,
            AttachmentKind::MdPull => 1,
            AttachmentKind::MdGenerated => 2,
            AttachmentKind::User => 3,
        });
    }
    slots
}

fn role_for_user_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("pdf") => "pdf",
        Some("md" | "markdown") => "md",
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "tif" | "tiff") => "figure",
        _ => "note",
    }
}

fn resolve_user_path(raw: &str) -> Result<PathBuf> {
    ensure!(!raw.trim().is_empty(), "路径不能为空");
    let path = config::expand_path(raw);
    ensure!(
        path.is_file(),
        "文件不存在或不是普通文件：{}",
        path.display()
    );
    fs::canonicalize(&path).with_context(|| format!("解析路径 {}", path.display()))
}

fn text_status_for_role(role: &str) -> &'static str {
    if role == "pdf" {
        "missing"
    } else {
        "available"
    }
}

pub fn add_user(cfg: &Config, work_id: &str, raw_path: &str) -> Result<(Work, FileRecord)> {
    let path = resolve_user_path(raw_path)?;
    let role = role_for_user_path(&path);
    let (sha256, bytes) = sha256_file(&path)?;
    let mut conn = db::open_optional_rw_migrated(&cfg.db_path())?.context("文献库未初始化")?;
    let work = load_work(&conn, work_id)?.context("文献已变动，请按 R 刷新")?;
    ensure!(work.status != "archived", "已归档文献不能添加附件");
    let owner: Option<(String, String)> = conn
        .query_row(
            "SELECT work_id, path FROM files WHERE path=?1",
            params![path.to_string_lossy()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((owner_id, _)) = owner {
        if owner_id == work_id {
            bail!("附件已存在：{}", path.display());
        }
        bail!("文件已属于文献 {owner_id}：{}", path.display());
    }
    let ts = now();
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO files(file_id, work_id, role, path, sha256, bytes,
            text_status, version, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8)",
        params![
            file_id_for_path(&path),
            work_id,
            role,
            path.to_string_lossy(),
            sha256,
            bytes,
            text_status_for_role(role),
            ts
        ],
    )?;
    record_event(
        &tx,
        "attach",
        Some(work_id),
        &serde_json::json!({"kind": "user", "role": role, "path": path}),
    )?;
    tx.commit()?;
    let work = load_work(&conn, work_id)?.context("文献已移除")?;
    let record = work
        .files
        .iter()
        .find(|file| file.path == path)
        .cloned()
        .context("附件已移除")?;
    Ok((work, record))
}

pub fn replace_user(
    cfg: &Config,
    work_id: &str,
    file_id: &str,
    raw_path: &str,
) -> Result<(Work, FileRecord)> {
    let path = resolve_user_path(raw_path)?;
    let role = role_for_user_path(&path);
    let (sha256, bytes) = sha256_file(&path)?;
    let mut conn = db::open_optional_rw_migrated(&cfg.db_path())?.context("文献库未初始化")?;
    let work = load_work(&conn, work_id)?.context("文献已变动，请按 R 刷新")?;
    let old = work
        .files
        .iter()
        .find(|file| file.file_id == file_id)
        .context("附件已变动，请按 R 刷新")?;
    let kind = kind_of(cfg, old);
    ensure!(
        kind == AttachmentKind::User,
        "{} 是官方附件，不能修改；只能删除后重建",
        kind.label()
    );
    let owner: Option<String> = conn
        .query_row(
            "SELECT work_id FROM files WHERE path=?1 AND file_id<>?2",
            params![path.to_string_lossy(), file_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(owner) = owner {
        bail!("文件已属于文献 {owner}：{}", path.display());
    }
    let version: i64 = conn.query_row(
        "SELECT version FROM files WHERE file_id=?1",
        params![file_id],
        |r| r.get(0),
    )?;
    let ts = now();
    let tx = conn.transaction()?;
    if old.path == path {
        tx.execute(
            "UPDATE files SET sha256=?2, bytes=?3, role=?4, text_status=?5,
                version=version+1, added_at=?6 WHERE file_id=?1",
            params![file_id, sha256, bytes, role, text_status_for_role(role), ts],
        )?;
    } else {
        // file_id is derived from the path; replace the row so chunks for the
        // old file disappear and the unique path constraint stays authoritative.
        tx.execute("DELETE FROM files WHERE file_id=?1", params![file_id])?;
        tx.execute(
            "INSERT INTO files(file_id, work_id, role, path, sha256, bytes,
                text_status, version, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                file_id_for_path(&path),
                work_id,
                role,
                path.to_string_lossy(),
                sha256,
                bytes,
                text_status_for_role(role),
                version + 1,
                ts
            ],
        )?;
    }
    record_event(
        &tx,
        "replace-attachment",
        Some(work_id),
        &serde_json::json!({
            "kind": "user",
            "old_path": old.path,
            "path": path,
            "role": role,
        }),
    )?;
    tx.commit()?;
    let work = load_work(&conn, work_id)?.context("文献已移除")?;
    let record = work
        .files
        .iter()
        .find(|file| file.path == path)
        .cloned()
        .context("附件已移除")?;
    Ok((work, record))
}

/// Delete an attachment record only.  The file on disk and historical version
/// files stay intact; official slots show up as missing placeholders and can
/// be rebuilt from the attachment panel.
pub fn delete(cfg: &Config, work_id: &str, file_id: &str) -> Result<AttachmentKind> {
    let mut conn = db::open_optional_rw_migrated(&cfg.db_path())?.context("文献库未初始化")?;
    let work = load_work(&conn, work_id)?.context("文献已变动，请按 R 刷新")?;
    let file = work
        .files
        .iter()
        .find(|file| file.file_id == file_id)
        .context("附件已变动，请按 R 刷新")?
        .clone();
    let kind = kind_of(cfg, &file);
    let ts = now();
    let tx = conn.transaction()?;
    let removed = tx.execute(
        "DELETE FROM files WHERE file_id=?1 AND work_id=?2",
        params![file_id, work_id],
    )?;
    ensure!(removed == 1, "附件已变动，请按 R 刷新");
    if kind == AttachmentKind::MdGenerated {
        tx.execute(
            "DELETE FROM meta WHERE key=?1",
            [format!("md-history:{work_id}")],
        )?;
    }
    if kind == AttachmentKind::PdfPull {
        tx.execute(
            "DELETE FROM meta WHERE key=?1 AND value=?2",
            params![
                format!("current-pdf:{work_id}"),
                file.path.to_string_lossy()
            ],
        )?;
        tx.execute(
            "DELETE FROM meta WHERE key=?1",
            [format!("pdf-status:{work_id}")],
        )?;
    }
    record_event(
        &tx,
        "detach",
        Some(work_id),
        &serde_json::json!({
            "kind": kind.key(),
            "role": file.role,
            "path": file.path,
            "at": ts,
        }),
    )?;
    tx.commit()?;
    Ok(kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn cfg(root: &str) -> Config {
        Config {
            data_dir: PathBuf::from(root),
            corpus_root: PathBuf::from(root),
            model_dir: None,
        }
    }

    fn file(role: &str, path: &str, quality: Option<&str>) -> FileRecord {
        FileRecord {
            file_id: "f".into(),
            work_id: "w".into(),
            role: role.into(),
            path: PathBuf::from(path),
            sha256: "0".repeat(64),
            bytes: 1,
            text_status: "available".into(),
            text_quality: quality.map(ToOwned::to_owned),
        }
    }

    #[test]
    fn official_and_user_attachments_are_distinguished() {
        let cfg = cfg("/data");
        assert_eq!(
            kind_of(&cfg, &file("pdf", "/data/remote/openalex/W1.pdf", None)),
            AttachmentKind::PdfPull
        );
        assert_eq!(
            kind_of(
                &cfg,
                &file("remote-report", "/data/remote/openalex/W1.md", None)
            ),
            AttachmentKind::MdPull
        );
        assert_eq!(
            kind_of(
                &cfg,
                &file(
                    "md",
                    "/data/text/versions/revision-x/paper.md",
                    Some("regenerated")
                )
            ),
            AttachmentKind::MdGenerated
        );
        assert_eq!(
            kind_of(&cfg, &file("md", "/data/text/w1/paper.md", None)),
            AttachmentKind::MdGenerated
        );
        // A user-imported PDF/MD keeps its original external path and is never
        // mistaken for a rebuildable official field.
        assert_eq!(
            kind_of(&cfg, &file("pdf", "/home/user/downloads/paper.pdf", None)),
            AttachmentKind::User
        );
        assert_eq!(
            kind_of(&cfg, &file("md", "/home/user/notes/paper.md", None)),
            AttachmentKind::User
        );
        assert_eq!(
            kind_of(
                &cfg,
                &file("md", "/home/user/paper.md", Some("regenerated"))
            ),
            AttachmentKind::MdGenerated
        );
    }
}
