//! Hot-path "read a paper's Markdown" resolver.
//!
//! `paperlit read "<query>"` accepts a work_id, title, alias, DOI, arXiv id, or
//! filename and returns the best local Markdown file.  It prefers full text
//! (`md` / `remote-report`) and falls back to notes for note-only works.

use std::fs;
use std::path::PathBuf;

use anyhow::Result;
use rusqlite::Connection;

use crate::config::Config;
use crate::db::{load_work, open_optional_readonly};
use crate::error::{not_found, unavailable};
use crate::model::Work;
use crate::query::{self, FindOptions};

#[derive(Debug, Clone, Default)]
pub struct ReadOptions {
    pub path_only: bool,
    pub note: bool,
    pub all: bool,
}

#[derive(Debug, Clone)]
pub struct ReadResult {
    pub work: Work,
    pub path: PathBuf,
    pub paths: Vec<PathBuf>,
    pub role: String,
    pub text: String,
}

pub(crate) fn priority(
    f: &crate::model::FileRecord,
) -> (bool, bool, u8, bool, std::cmp::Reverse<i64>) {
    let quality = match f.text_quality.as_deref() {
        Some("abstract-only") => 2,
        Some("supplement") => 3,
        _ => 0,
    };
    (
        f.text_quality.as_deref() != Some("regenerated"),
        f.text_status == "low_quality",
        quality,
        f.role != "md",
        std::cmp::Reverse(f.bytes),
    )
}

pub fn read(cfg: &Config, query: &str, opts: &ReadOptions) -> Result<ReadResult> {
    let query = query.trim();
    if query.is_empty() {
        return Err(crate::error::fail(2, "empty read query"));
    }
    let Some(conn) = open_optional_readonly(&cfg.db_path())? else {
        return Err(unavailable("catalog not initialized; run `paperlit init`"));
    };
    let work = resolve_work(&conn, query, opts.all)?.ok_or_else(|| {
        if opts.all {
            not_found(format!("no local work matches {query:?}"))
        } else {
            not_found(format!(
                "no curated local work matches {query:?}; use a work_id or add --all for remote-cache"
            ))
        }
    })?;

    let mut files: Vec<_> = if opts.note {
        work.files.iter().filter(|f| f.role == "note").collect()
    } else {
        work.files
            .iter()
            .filter(|f| f.role == "md" || f.role == "remote-report")
            .collect()
    };
    // A note-only work should still be readable without forcing --note.
    if files.is_empty() && !opts.note && work.files.iter().all(|f| f.role == "note") {
        files = work.files.iter().filter(|f| f.role == "note").collect();
    }
    if !files.is_empty() {
        // Pick usable full text first: converted PDF markdown, then a full
        // remote report, and only then low-quality/abstract-only text.
        files.sort_by_key(|f| priority(f));
        if files[0].text_quality.as_deref() == Some("regenerated") {
            // read --path is the active document; get --md still lists originals.
            files.truncate(1);
        }
    }
    if files.is_empty() {
        let kind = if opts.note { "note" } else { "Markdown" };
        return Err(not_found(format!(
            "work {} has no {kind} file (available: {})",
            work.work_id,
            work.files
                .iter()
                .map(|f| f.role.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let first_path = files[0].path.clone();
    let role = files[0].role.clone();
    let paths: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
    let text = fs::read_to_string(&first_path)
        .map_err(|e| anyhow::anyhow!("reading {}: {e}", first_path.display()))?;
    Ok(ReadResult {
        work,
        path: first_path,
        paths,
        role,
        text,
    })
}

fn resolve_work(conn: &Connection, query: &str, all: bool) -> Result<Option<Work>> {
    // work_id first: works even for remote-cache, no search needed.
    if let Some(work) = load_work(conn, query)? {
        return Ok(Some(work));
    }
    let hits = query::find_in(conn, query, &FindOptions { all, limit: 5 })?;
    if let Some(hit) = hits.first() {
        return load_work(conn, &hit.work_id);
    }
    Ok(None)
}
