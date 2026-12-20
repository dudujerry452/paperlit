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
    // Do not hold a write lock while parsing a PDF. Discard only our new
    // temporary directory on failure, including any sidecar figures.
    let mut pending = None;
    match action {
        Change::Regenerate => {
            let mut pdfs = work
                .files
                .iter()
                .filter(|f| f.role == "pdf" && f.path.is_file());
            let pdf = pdfs.next().context("没有可用的 PDF 附件")?;
            ensure!(
                pdfs.all(|p| p.sha256 == pdf.sha256),
                "存在多份不同的 PDF，未自动选择"
            );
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
