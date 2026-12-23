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

use anyhow::{ensure, Context, Result};
use rusqlite::params;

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
/// panel imports live under attachments/, while legacy links and ingested
/// files may still refer to external paths.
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
    import_user(cfg, work_id, None, raw_path)
}

pub fn replace_user(
    cfg: &Config,
    work_id: &str,
    file_id: &str,
    raw_path: &str,
) -> Result<(Work, FileRecord)> {
    import_user(cfg, work_id, Some(file_id), raw_path)
}

/// Keep the original filename, including its extension, even on collisions.
/// The private directory is removed on any error until the catalog commits.
fn copy_user_file(
    cfg: &Config,
    work_id: &str,
    source: &Path,
) -> Result<(tempfile::TempDir, PathBuf)> {
    ensure!(
        Path::new(work_id).file_name() == Some(work_id.as_ref()),
        "无效文献编号"
    );
    let base = cfg.data_dir.join("attachments");
    let dir = base.join(work_id);
    ensure!(
        !base.is_symlink() && !dir.is_symlink(),
        "附件目录不能是符号链接"
    );
    fs::create_dir_all(&dir).with_context(|| format!("创建附件目录 {}", dir.display()))?;
    let pending = tempfile::Builder::new()
        .prefix("import-")
        .tempdir_in(fs::canonicalize(dir)?)?;
    let path = pending
        .path()
        .join(source.file_name().context("缺少文件名")?);
    ensure!(path.to_str().is_some(), "附件路径必须为 UTF-8");
    let mut input = fs::File::open(source)?;
    let mut output = fs::File::create_new(&path)?;
    let size = input.metadata()?.len();
    let copied = std::io::copy(&mut input, &mut output)
        .with_context(|| format!("复制附件 {}", source.display()))?;
    ensure!(copied == size, "复制期间文件大小发生变化，请重试");
    output.sync_all()?;
    Ok((pending, path))
}

fn import_user(
    cfg: &Config,
    work_id: &str,
    replace: Option<&str>,
    raw_path: &str,
) -> Result<(Work, FileRecord)> {
    let source = resolve_user_path(raw_path)?;
    let mut conn = db::open_optional_rw_migrated(&cfg.db_path())?.context("文献库未初始化")?;
    let work = load_work(&conn, work_id)?.context("文献已变动，请按 R 刷新")?;
    ensure!(work.status != "archived", "已归档文献不能修改附件");
    let old = if let Some(id) = replace {
        let old = work
            .files
            .iter()
            .find(|f| f.file_id == id)
            .context("附件已变动，请按 R 刷新")?;
        let kind = kind_of(cfg, old);
        ensure!(
            !kind.is_official(),
            "{} 是官方附件，不能修改；请用拉取或生成操作",
            kind.label()
        );
        Some(old)
    } else {
        None
    };

    // Read and hash outside the write transaction. Hash the copy, not the
    // original, which is no longer needed after the import.
    let (pending, path) = copy_user_file(cfg, work_id, &source)?;
    let role = role_for_user_path(&path);
    let (sha256, bytes) = sha256_file(&path)?;
    let ts = now();
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let active: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM works WHERE work_id=?1 AND status<>'archived')",
        [work_id],
        |r| r.get(0),
    )?;
    ensure!(active, "文献已变动，请按 R 刷新");
    let mut event = serde_json::json!({"kind":"user", "role":role, "path":path});
    let (action, version) = if let Some(old) = old {
        // Changing the path changes file_id. Cascading the old row removes
        // its stale chunks; rollback restores them if registration fails.
        let version: i64 = tx.query_row(
            "DELETE FROM files WHERE work_id=?1 AND file_id=?2 AND path=?3 AND role=?4 AND sha256=?5 RETURNING version",
            params![work_id, old.file_id, old.path.to_string_lossy(), old.role, old.sha256],
            |r| r.get(0),
        ).context("附件已变动，请按 R 刷新")?;
        event["old_path"] = serde_json::json!(old.path);
        ("replace-attachment", version + 1)
    } else {
        ("attach", 1)
    };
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
            version,
            ts
        ],
    )?;
    record_event(&tx, action, Some(work_id), &event)?;
    let work = load_work(&tx, work_id)?.context("文献已移除")?;
    let record = work
        .files
        .iter()
        .find(|file| file.path == path)
        .cloned()
        .context("附件已移除")?;
    tx.commit()?;
    let _ = pending.keep();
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

    fn catalog(root: &Path) -> Config {
        let cfg = cfg(root.to_str().unwrap());
        let db = db::open_or_create(&cfg.db_path()).unwrap();
        db.execute_batch(
            "INSERT INTO works(work_id,kind,title,title_norm,created_at,updated_at)
             VALUES ('w','paper','paper','paper',1,1);",
        )
        .unwrap();
        cfg
    }

    #[test]
    fn collisions_and_replacements_keep_independent_copies() -> Result<()> {
        let root = tempfile::tempdir()?;
        let cfg = catalog(root.path());
        let source = root.path().join("图 1.pdf");
        let raw = source.to_str().unwrap();
        fs::write(&source, "one")?;
        let (_, first) = add_user(&cfg, "w", raw)?;
        fs::write(&source, "two")?;
        let (_, second) = add_user(&cfg, "w", raw)?;
        assert_ne!(first.path, second.path);
        for f in [&first, &second] {
            assert!(f.path.starts_with(root.path().join("attachments/w")));
            assert_eq!(f.path.file_name(), source.file_name());
            assert_eq!(f.role, "pdf");
            assert_eq!(kind_of(&cfg, f), AttachmentKind::User);
            assert_eq!(sha256_file(&f.path)?, (f.sha256.clone(), f.bytes));
        }
        fs::write(&source, "three")?;
        let (work, third) = replace_user(&cfg, "w", &first.file_id, raw)?;
        assert_eq!(work.files.len(), 2);
        assert!(work.files.iter().all(|f| f.file_id != first.file_id));
        assert_eq!(fs::read_to_string(&first.path)?, "one");
        assert_eq!(fs::read_to_string(&second.path)?, "two");
        assert_eq!(fs::read_to_string(&third.path)?, "three");
        fs::write(&third.path, "edited")?;
        assert_eq!(fs::read_to_string(&source)?, "three");
        Ok(())
    }

    #[test]
    fn registration_failure_preserves_old_row_and_discards_pending_copy() -> Result<()> {
        let root = tempfile::tempdir()?;
        let cfg = catalog(root.path());
        let source = root.path().join("note.md");
        fs::write(&source, "old")?;
        let raw = source.to_str().unwrap();
        let (_, old) = add_user(&cfg, "w", raw)?;
        let db = db::open_or_create(&cfg.db_path())?;
        db.execute_batch(
            "CREATE TRIGGER fail_event BEFORE INSERT ON events BEGIN
                SELECT RAISE(ABORT, 'fixture rollback'); END;",
        )?;
        fs::write(&source, "new")?;
        let err = replace_user(&cfg, "w", &old.file_id, raw).unwrap_err();
        assert!(err.to_string().contains("fixture rollback"));
        assert!(add_user(&cfg, "w", raw).is_err());
        assert_eq!(fs::read_dir(root.path().join("attachments/w"))?.count(), 1);
        let saved = load_work(&db, "w")?.unwrap();
        assert_eq!(saved.files.len(), 1);
        assert_eq!(saved.files[0].path, old.path);
        assert_eq!(fs::read_to_string(old.path)?, "old");
        assert_eq!(fs::read_to_string(source)?, "new");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn attachment_dirs_cannot_redirect_imports() -> Result<()> {
        let root = tempfile::tempdir()?;
        let cfg = catalog(root.path());
        let source = root.path().join("file.md");
        fs::write(&source, "test")?;
        assert!(copy_user_file(&cfg, "../escape", &source).is_err());
        let external = tempfile::tempdir()?;
        std::os::unix::fs::symlink(external.path(), root.path().join("attachments"))?;
        assert!(add_user(&cfg, "w", source.to_str().unwrap()).is_err());
        assert_eq!(fs::read_dir(external.path())?.count(), 0);
        Ok(())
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
        // Managed copies and legacy external links are both user attachments.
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
