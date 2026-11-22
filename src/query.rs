//! Deterministic local exact search (M1).
//!
//! Order: DOI -> arXiv -> work_id -> alias/filename -> FTS5 -> trigram fuzzy.
//! Every hit carries a human-readable `match_reason`.

use std::collections::HashMap;

use anyhow::Result;
use rusqlite::{params, Connection};

use crate::config::Config;
use crate::db::{self, load_work, open_optional_readonly};
use crate::error::unavailable;
use crate::metadata::{extract_arxiv, extract_doi};
use crate::model::{Hit, Work};
use crate::text;

#[derive(Debug, Clone)]
pub struct FindOptions {
    pub all: bool,
    pub limit: usize,
}

pub fn find(cfg: &Config, query: &str, opts: &FindOptions) -> Result<Vec<Hit>> {
    let Some(conn) = open_optional_readonly(&cfg.db_path())? else {
        return Err(unavailable(
            "catalog not initialized; run `paperlit init` and `paperlit ingest ~/papers`",
        ));
    };
    find_in(&conn, query, opts)
}

pub fn find_in(conn: &Connection, query: &str, opts: &FindOptions) -> Result<Vec<Hit>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let limit = opts.limit.clamp(1, 500);
    let mut hits: HashMap<String, Hit> = HashMap::new();
    let status_clause = if opts.all {
        "w.status IN ('curated','remote-cache','stub')"
    } else {
        "w.status = 'curated'"
    };

    // 0. A DOI/arXiv-looking query must not drift into fuzzy matching.
    if let Some(doi) = doi_like(query) {
        let sql =
            format!("SELECT w.work_id FROM works w WHERE w.doi_norm = ?1 AND {status_clause}");
        for work_id in query_ids(conn, &sql, &doi)? {
            insert_hit(conn, &mut hits, &work_id, 1.0, format!("doi={doi}"))?;
        }
        return Ok(finish(hits, limit));
    }
    if let Some(arxiv) = arxiv_like(query) {
        let sql =
            format!("SELECT w.work_id FROM works w WHERE w.arxiv_norm = ?1 AND {status_clause}");
        for work_id in query_ids(conn, &sql, &arxiv)? {
            insert_hit(conn, &mut hits, &work_id, 1.0, format!("arxiv={arxiv}"))?;
        }
        return Ok(finish(hits, limit));
    }

    let norm = normalize_query(query);

    // 1. work_id exact.
    let sql = format!("SELECT w.work_id FROM works w WHERE w.work_id = ?1 AND {status_clause}");
    for work_id in query_ids(conn, &sql, &norm)? {
        insert_hit(conn, &mut hits, &work_id, 1.0, "work_id".into())?;
    }

    // 2. alias / filename exact.
    let sql = format!(
        "SELECT DISTINCT a.work_id, a.kind FROM aliases a JOIN works w ON w.work_id = a.work_id
         WHERE a.alias_norm = ?1 AND {status_clause}"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![norm], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (work_id, kind) = row?;
        insert_hit(
            conn,
            &mut hits,
            &work_id,
            0.95,
            format!("alias={query} ({kind})"),
        )?;
    }

    // 3. FTS5, all tokens must match (AND).
    let tokens = text::tokens(query);
    if !tokens.is_empty() {
        let fts_query = tokens
            .iter()
            .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" AND ");
        let sql = format!(
            "SELECT f.work_id, bm25(works_fts) AS rank
             FROM works_fts f JOIN works w ON w.work_id = f.work_id
             WHERE works_fts MATCH ?1 AND {status_clause}
             ORDER BY rank LIMIT ?2"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![fts_query, limit as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
        })?;
        for row in rows {
            let (work_id, rank) = row?;
            let score = 0.75 + 0.15 / (1.0 + rank.abs().min(10.0));
            insert_hit(
                conn,
                &mut hits,
                &work_id,
                score.min(0.90),
                format!("fts: {}", tokens.join(" AND ")),
            )?;
        }
    }

    // 4. Trigram fuzzy fallback (offline, deterministic).
    if hits.is_empty() {
        let qgrams = text::trigrams(query);
        let mut stmt = conn.prepare(
            "SELECT w.work_id, w.title, w.status,
                    (SELECT group_concat(al.alias, ' | ') FROM aliases al WHERE al.work_id = w.work_id)
             FROM works w WHERE w.status <> 'archived'",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        let mut candidates: Vec<(String, f64, String)> = Vec::new();
        for row in rows {
            let (work_id, title, status, aliases) = row?;
            if !opts.all && status != "curated" {
                continue;
            }
            let mut best: f64 = text::jaccard(&qgrams, &text::trigrams(&title));
            let mut matched = title.clone();
            if let Some(aliases) = aliases {
                for alias in aliases.split(" | ") {
                    let sim = text::jaccard(&qgrams, &text::trigrams(alias));
                    if sim > best {
                        best = sim;
                        matched = alias.to_string();
                    }
                }
            }
            if best >= 0.45 {
                candidates.push((work_id, best, matched));
            }
        }
        candidates.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        for (work_id, sim, matched) in candidates.into_iter().take(limit) {
            insert_hit(
                conn,
                &mut hits,
                &work_id,
                0.4 + 0.5 * sim,
                format!("fuzzy(jaccard={sim:.2}) ~ {matched}"),
            )?;
        }
    }

    Ok(finish(hits, limit))
}

fn finish(hits: HashMap<String, Hit>, limit: usize) -> Vec<Hit> {
    let mut out: Vec<Hit> = hits.into_values().collect();
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.work_id.cmp(&b.work_id))
    });
    out.truncate(limit);
    out
}

fn insert_hit(
    conn: &Connection,
    hits: &mut HashMap<String, Hit>,
    work_id: &str,
    score: f64,
    reason: String,
) -> Result<()> {
    let Some(work) = load_work(conn, work_id)? else {
        return Ok(());
    };
    let better = hits.get(work_id).map(|h| score > h.score).unwrap_or(true);
    if better {
        hits.insert(work_id.to_string(), Hit::from_work(&work, score, reason));
    }
    Ok(())
}

fn query_ids(conn: &Connection, sql: &str, value: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params![value], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn doi_like(query: &str) -> Option<String> {
    let q = text::normalize_doi(query);
    if q.starts_with("10.") && q.contains('/') {
        return Some(q);
    }
    extract_doi(query)
}

fn arxiv_like(query: &str) -> Option<String> {
    let lower = query.trim().to_ascii_lowercase();
    if lower.starts_with("arxiv") || lower.contains("arxiv.org/abs/") {
        return extract_arxiv(query);
    }
    // Bare identifiers such as `2212.06125` or `hep-th/9901001`.
    static NEW: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static OLD: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let new = NEW.get_or_init(|| regex::Regex::new(r"^[0-9]{4}\.[0-9]{4,5}(v[0-9]+)?$").unwrap());
    let old = OLD.get_or_init(|| regex::Regex::new(r"^[a-z-]+/[0-9]{7}(v[0-9]+)?$").unwrap());
    if new.is_match(&lower) || old.is_match(&lower) {
        return Some(text::normalize_arxiv(&lower));
    }
    None
}

/// `find` accepts natural multi-word queries; both spaces and punctuation are
/// normalised the same way as alias keys.
fn normalize_query(query: &str) -> String {
    text::normalize(query)
}

/// Return `get`-style paths constrained by role.
pub fn get_paths(work: &Work, role: Option<&str>) -> Vec<std::path::PathBuf> {
    match role {
        None => work.files.iter().map(|f| f.path.clone()).collect(),
        // A promoted remote report is Markdown too; keep `get --md` usable for
        // both local full text and remote-cache reports.
        Some("md") => work
            .files
            .iter()
            .filter(|f| f.role == "md" || f.role == "remote-report")
            .map(|f| f.path.clone())
            .collect(),
        Some(role) => work
            .files
            .iter()
            .filter(|f| f.role == role)
            .map(|f| f.path.clone())
            .collect(),
    }
}

/// Rebuild the exact FTS index.
pub fn reindex_exact(cfg: &Config) -> Result<()> {
    let Some(conn) = crate::db::open_optional_rw(&cfg.db_path())? else {
        return Err(unavailable("catalog not initialized"));
    };
    db::rebuild_fts(&conn)
}
