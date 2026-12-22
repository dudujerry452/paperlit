//! Explicit, reversible Markdown changes. Originals never leave the catalog.
//! Only the current generated attachment is live; undo pops its immutable path.
use std::{fs, path::PathBuf};

use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::{config::Config, convert, db, error, metadata::sha256_file, model::Work};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Regenerate,
    Restore,
}

#[derive(Serialize, Deserialize, Default)]
struct History {
    original: Option<PathBuf>,
    versions: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
pub struct Changed {
    pub work_id: String,
    pub previous: Option<PathBuf>,
    pub current: Option<PathBuf>,
    pub can_restore: bool,
}

fn history(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
        .optional()?)
}

fn default_path(work: &Work) -> Option<PathBuf> {
    work.files
        .iter()
        .filter(|f| matches!(f.role.as_str(), "md" | "remote-report"))
        .min_by_key(|f| crate::read::priority(f))
        .map(|f| f.path.clone())
}

pub fn change(cfg: &Config, id: &str, action: Change) -> Result<Changed> {
    let mut conn = db::open_optional_rw_migrated(&cfg.db_path())?
        .ok_or_else(|| error::unavailable("文献库未初始化"))?;
    let work =
        db::load_work(&conn, id)?.ok_or_else(|| error::not_found(format!("没有文献 {id}")))?;
    let key = format!("md-history:{id}");
    let snapshot = history(&conn, &key)?;
    let previous = default_path(&work);
    let mut stack: History = match &snapshot {
        Some(json) => serde_json::from_str(json)?,
        None => History {
            original: previous.clone(),
            ..History::default()
        },
    };
    let active = stack.versions.last().cloned();
    ensure!(
        active.as_ref()
            == work
                .files
                .iter()
                .find(|f| f.role == "md" && f.text_quality.as_deref() == Some("regenerated"))
                .map(|f| &f.path),
        "MD 版本记录与附件不符，未切换"
    );

    ensure!(
        action == Change::Restore || work.status == "curated" || work.status == "remote-cache",
        "仅支持本地文献和已缓存文献"
    );
    // Markdown generation requires a usable PDF.  When it is absent, pull the
    // official PDF first; refetch_pdf also converts and applies that new
    // Markdown version, so no second generation is needed.
    if action == Change::Regenerate
        && !work
            .files
            .iter()
            .any(|f| f.role == "pdf" && f.path.is_file())
    {
        let has_pdf_rows = work.files.iter().any(|f| f.role == "pdf");
        drop(conn);
        let report = crate::remote::refetch_pdf(cfg, id, has_pdf_rows, true)
            .context("没有可用的 PDF 附件，自动拉取 PDF 失败")?;
        ensure!(
            report.md.is_some(),
            "PDF 已拉取，但未能生成 Markdown{}",
            if report.warnings.is_empty() {
                String::new()
            } else {
                format!("：{}", report.warnings.join("; "))
            }
        );
        return Ok(Changed {
            work_id: id.to_owned(),
            previous: report.previous,
            current: report.current,
            can_restore: report.can_restore,
        });
    }
    // Do not hold a write lock while parsing a PDF. Discard only our new
    // temporary directory on failure, including any sidecar figures.
    let mut pending = None;
    match action {
        Change::Regenerate => {
            let mut pdfs = work
                .files
                .iter()
                .filter(|f| f.role == "pdf" && f.path.is_file());
            let selected = history(&conn, &format!("current-pdf:{id}"))?;
            let pdf = if let Some(selected) = selected {
                work.files
                    .iter()
                    .find(|f| {
                        f.role == "pdf"
                            && f.path.is_file()
                            && f.path == std::path::Path::new(&selected)
                    })
                    .context("当前 PDF 附件已变动，请刷新重试")?
            } else {
                let pdf = pdfs.next().context("没有可用的 PDF 附件")?;
                ensure!(
                    pdfs.all(|p| p.sha256 == pdf.sha256),
                    "存在多份不同的 PDF，未自动选择"
                );
                pdf
            };
            let root = cfg.data_dir.join("text").join("versions");
            fs::create_dir_all(&root)?;
            let dir = tempfile::Builder::new()
                .prefix("revision-")
                .tempdir_in(root)?;
            let target = dir.path().join("paper.md");
            let result = convert::convert_pdf(&pdf.path, &target)?;
            ensure!(result.text_status == "available", "MD 正文太少，保留原版");
            stack.versions.push(target);
            pending = Some(dir);
        }
        Change::Restore => {
            stack.versions.pop().context("没有可恢复的上个版本")?;
        }
    }
    let current = stack.versions.last().or(stack.original.as_ref()).cloned();
    if let Some(path) = &current {
        ensure!(path.is_file(), "上个版本不存在，未切换：{}", path.display());
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(history(&tx, &key)? == snapshot, "版本已变动，请刷新重试");
    let fresh = db::load_work(&tx, id)?.context("文献已移除")?;
    ensure!(fresh.files == work.files, "附件已变动，请刷新重试");
    if let Some(old) = active {
        let removed = tx.execute(
            "DELETE FROM files WHERE work_id=?1 AND role='md' AND text_quality='regenerated' AND path=?2",
            params![id, old.to_string_lossy()])?;
        ensure!(removed == 1, "当前版本已变动");
    }
    if let Some(path) = stack.versions.last() {
        let (hash, bytes) = sha256_file(path)?;
        let content = fs::read_to_string(path)?;
        let pages = convert::count_pages(&content);
        ensure!(
            convert::assess_quality(&content, pages).0 == "available",
            "版本正文太少，未切换"
        );
        tx.execute(
            "INSERT INTO files(file_id,work_id,role,path,sha256,bytes,pages,text_status,text_quality,version,added_at)
             VALUES(?1,?2,'md',?3,?4,?5,?6,'available','regenerated',?7,?8)",
            params![db::file_id_for_path(path), id, path.to_string_lossy(), hash, bytes, pages,
                    stack.versions.len()+1, db::now()])?;
        tx.execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES(?1,?2)",
            params![key, serde_json::to_string(&stack)?],
        )?;
    } else {
        ensure!(
            default_path(&db::load_work(&tx, id)?.context("文献已移除")?) == current,
            "原始附件已变动，未切换"
        );
        tx.execute("DELETE FROM meta WHERE key=?1", [&key])?;
    }
    // Do not return obsolete snippets. Re-embedding remains an explicit action.
    tx.execute(
        "DELETE FROM chunks WHERE work_id=?1 AND file_id IN
                (SELECT file_id FROM files WHERE work_id=?1 AND role='md')",
        [id],
    )?;
    let result = Changed {
        work_id: id.to_owned(),
        previous,
        current,
        can_restore: !stack.versions.is_empty(),
    };
    let event = match action {
        Change::Regenerate => "regen-md",
        Change::Restore => "restore-md",
    };
    db::record_event(&tx, event, Some(id), &serde_json::to_value(&result)?)?;
    tx.commit()?;
    if let Some(dir) = pending {
        let _ = dir.keep();
    }
    Ok(result)
}

/// Attach a freshly fetched PDF and, when conversion produced usable Markdown,
/// switch to that Markdown as a new reversible version. Old PDFs and reports
/// stay in the catalog; failure before commit leaves the old state untouched.
pub fn apply_refetch(
    cfg: &Config,
    id: &str,
    pdf_path: &std::path::Path,
    md_path: Option<&std::path::Path>,
) -> Result<Changed> {
    let mut conn = db::open_optional_rw_migrated(&cfg.db_path())?
        .ok_or_else(|| error::unavailable("文献库未初始化"))?;
    let work =
        db::load_work(&conn, id)?.ok_or_else(|| error::not_found(format!("没有文献 {id}")))?;
    ensure!(
        work.status == "curated" || work.status == "remote-cache",
        "仅支持本地文献和已缓存文献"
    );
    let pdf_bytes = fs::read(pdf_path)?;
    ensure!(
        pdf_bytes.len() > 1000 && pdf_bytes.starts_with(b"%PDF-"),
        "新 PDF 无效，未切换"
    );
    let (pdf_sha, pdf_size) = sha256_file(pdf_path)?;
    let key = format!("md-history:{id}");
    let snapshot = history(&conn, &key)?;
    let previous = default_path(&work);
    let mut stack: History = match &snapshot {
        Some(json) => serde_json::from_str(json)?,
        None => History {
            original: previous.clone(),
            ..History::default()
        },
    };
    let active = stack.versions.last().cloned();
    ensure!(
        active.as_ref()
            == work
                .files
                .iter()
                .find(|f| f.role == "md" && f.text_quality.as_deref() == Some("regenerated"))
                .map(|f| &f.path),
        "MD 版本记录与附件不符，未切换"
    );
    let md_meta = if let Some(path) = md_path {
        let content = fs::read_to_string(path)?;
        let pages = convert::count_pages(&content);
        ensure!(
            convert::assess_quality(&content, pages).0 == "available",
            "新转换的正文太少，保留旧 Markdown"
        );
        let (hash, bytes) = sha256_file(path)?;
        Some((path.to_path_buf(), hash, bytes, pages))
    } else {
        None
    };
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(history(&tx, &key)? == snapshot, "版本已变动，请刷新重试");
    let fresh = db::load_work(&tx, id)?.context("文献已移除")?;
    ensure!(fresh.files == work.files, "附件已变动，请刷新重试");
    let ts = db::now();
    tx.execute(
        "INSERT INTO files(file_id,work_id,role,path,sha256,bytes,text_status,text_quality,version,added_at)
         VALUES(?1,?2,'pdf',?3,?4,?5,'available',NULL,1,?6)
         ON CONFLICT(path) DO UPDATE SET
            work_id=excluded.work_id, role='pdf', sha256=excluded.sha256,
            bytes=excluded.bytes, text_status='available', text_quality=NULL,
            version=files.version+1, added_at=excluded.added_at",
        params![
            db::file_id_for_path(pdf_path),
            id,
            pdf_path.to_string_lossy(),
            pdf_sha,
            pdf_size,
            ts
        ],
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO meta(key,value) VALUES(?1,?2)",
        params![format!("current-pdf:{id}"), pdf_path.to_string_lossy()],
    )?;
    tx.execute(
        "DELETE FROM meta WHERE key=?1",
        [format!("pdf-status:{id}")],
    )?;
    let current = if let Some((path, hash, bytes, pages)) = &md_meta {
        if let Some(old) = active {
            let removed = tx.execute(
                "DELETE FROM files WHERE work_id=?1 AND role='md' AND text_quality='regenerated' AND path=?2",
                params![id, old.to_string_lossy()],
            )?;
            ensure!(removed == 1, "当前版本已变动");
        }
        stack.versions.push(path.clone());
        tx.execute(
            "INSERT INTO files(file_id,work_id,role,path,sha256,bytes,pages,text_status,text_quality,version,added_at)
             VALUES(?1,?2,'md',?3,?4,?5,?6,'available','regenerated',?7,?8)",
            params![
                db::file_id_for_path(path),
                id,
                path.to_string_lossy(),
                hash,
                bytes,
                pages,
                stack.versions.len() + 1,
                ts
            ],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES(?1,?2)",
            params![key, serde_json::to_string(&stack)?],
        )?;
        tx.execute(
            "DELETE FROM chunks WHERE work_id=?1 AND file_id IN
                    (SELECT file_id FROM files WHERE work_id=?1 AND role='md')",
            [id],
        )?;
        Some(path.clone())
    } else {
        previous.clone()
    };
    let result = Changed {
        work_id: id.to_owned(),
        previous: previous.clone(),
        current: current.clone(),
        can_restore: !stack.versions.is_empty(),
    };
    db::record_event(
        &tx,
        "fetch-pdf",
        Some(id),
        &serde_json::json!({
            "pdf": pdf_path.to_string_lossy(),
            "md": md_path.map(|p| p.to_string_lossy()),
            "converted": md_meta.is_some(),
            "previous": previous,
            "current": current,
        }),
    )?;
    tx.commit()?;
    Ok(result)
}
