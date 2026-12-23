//! Maintenance commands: doctor, stats, link.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use anyhow::Result;
use rusqlite::{params, OptionalExtension};
use serde::Serialize;

use crate::config::Config;
use crate::db::{
    self, file_id_for_path, load_work, now, open_optional_readonly, open_optional_rw, record_event,
    schema_version,
};
use crate::error::{not_found, unavailable};
use crate::metadata::{sha256_file, Role};
use crate::model::Work;
use crate::schema::SCHEMA_VERSION;
use crate::semantic::{self, SemanticStats};
use crate::text;

#[derive(Debug, Clone, Serialize)]
pub struct Issue {
    pub severity: String,
    pub kind: String,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

impl Issue {
    fn warning(kind: &str, detail: impl Into<String>) -> Self {
        Self {
            severity: "warning".into(),
            kind: kind.into(),
            detail: detail.into(),
            work_id: None,
            path: None,
        }
    }
    fn error(kind: &str, detail: impl Into<String>) -> Self {
        Self {
            severity: "error".into(),
            kind: kind.into(),
            detail: detail.into(),
            work_id: None,
            path: None,
        }
    }
    fn info(kind: &str, detail: impl Into<String>) -> Self {
        Self {
            severity: "info".into(),
            kind: kind.into(),
            detail: detail.into(),
            work_id: None,
            path: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MissingText {
    pub work_id: String,
    pub title: String,
    pub pdf: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DuplicateHash {
    pub sha256: String,
    pub bytes: i64,
    pub paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AliasConflict {
    pub alias_norm: String,
    pub work_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelStatus {
    pub dir: PathBuf,
    pub ok: bool,
    pub files: BTreeMap<String, bool>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub ok: bool,
    pub schema_version: i64,
    pub expected_schema_version: i64,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub issues: Vec<Issue>,
    pub missing_text: Vec<MissingText>,
    pub orphan_files: Vec<PathBuf>,
    pub duplicate_hashes: Vec<DuplicateHash>,
    pub alias_conflicts: Vec<AliasConflict>,
    pub model: Option<ModelStatus>,
    pub semantic: Option<SemanticStats>,
    pub warnings: usize,
    pub errors: usize,
}

impl DoctorReport {
    pub fn human(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "paperlit doctor: {} (schema {} / {})\n",
            if self.ok { "ok" } else { "problems found" },
            self.schema_version,
            self.expected_schema_version
        ));
        out.push_str(&format!("  catalog: {}\n", self.db_path.display()));
        out.push_str(&format!(
            "  missing text: {}  orphan files: {}  duplicate hashes: {}  alias conflicts: {}\n",
            self.missing_text.len(),
            self.orphan_files.len(),
            self.duplicate_hashes.len(),
            self.alias_conflicts.len()
        ));
        for m in &self.missing_text {
            out.push_str(&format!("  [missing-text] {} {}\n", m.work_id, m.title));
        }
        for p in &self.orphan_files {
            out.push_str(&format!("  [orphan] {}\n", p.display()));
        }
        for d in &self.duplicate_hashes {
            out.push_str(&format!(
                "  [duplicate] {} ({} files)\n",
                &d.sha256[..12.min(d.sha256.len())],
                d.paths.len()
            ));
            for p in &d.paths {
                out.push_str(&format!("      {}\n", p.display()));
            }
        }
        for a in &self.alias_conflicts {
            out.push_str(&format!(
                "  [alias-conflict] {} -> {}\n",
                a.alias_norm,
                a.work_ids.join(", ")
            ));
        }
        for i in &self.issues {
            out.push_str(&format!("  [{}] {}: {}\n", i.severity, i.kind, i.detail));
        }
        if let Some(m) = &self.model {
            out.push_str(&format!("  [model] {} ({})\n", m.dir.display(), m.detail));
        }
        if let Some(s) = &self.semantic {
            out.push_str(&format!(
                "  [semantic] {} works / {}, {} chunks, coverage {:.1}%\n",
                s.works_indexed,
                s.works_total,
                s.chunks,
                s.coverage * 100.0
            ));
        }
        out.push_str(&format!(
            "  warnings: {}  errors: {}\n",
            self.warnings, self.errors
        ));
        out
    }
}

pub fn doctor(cfg: &Config) -> Result<DoctorReport> {
    let Some(conn) = open_optional_readonly(&cfg.db_path())? else {
        return Err(unavailable(
            "catalog not initialized; run `paperlit init` and `paperlit ingest [PATH]`",
        ));
    };
    let version = schema_version(&conn)?;
    let mut issues = Vec::new();
    if version != SCHEMA_VERSION {
        issues.push(Issue::error(
            "schema",
            format!("catalog schema {version}, expected {SCHEMA_VERSION}"),
        ));
    }

    let mut missing_text = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT w.work_id, w.title,
                    (SELECT f.path FROM files f
                     WHERE f.work_id=w.work_id AND f.role='pdf' ORDER BY f.path LIMIT 1)
             FROM works w
             WHERE w.status <> 'archived' AND w.kind = 'paper'
               AND EXISTS(SELECT 1 FROM files f WHERE f.work_id=w.work_id AND f.role='pdf')
               AND NOT EXISTS(SELECT 1 FROM files f WHERE f.work_id=w.work_id AND f.role='md')
               AND NOT EXISTS(SELECT 1 FROM files f
                              WHERE f.work_id=w.work_id AND f.role='remote-report'
                                AND (f.text_quality IS NULL OR f.text_quality <> 'abstract-only'))
             ORDER BY w.work_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(MissingText {
                work_id: r.get(0)?,
                title: r.get(1)?,
                pdf: r.get::<_, Option<String>>(2)?.map(PathBuf::from),
            })
        })?;
        for row in rows {
            missing_text.push(row?);
        }
    }

    let mut orphan_files = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT work_id, path FROM files ORDER BY path")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (work_id, path) = row?;
            let pb = PathBuf::from(&path);
            if !pb.exists() {
                let _ = work_id;
                orphan_files.push(pb);
            }
        }
    }

    let duplicate_hashes = duplicate_hashes(&conn)?;

    let mut alias_conflicts = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT alias_norm, group_concat(DISTINCT work_id)
             FROM aliases GROUP BY alias_norm
             HAVING count(DISTINCT work_id) > 1
             ORDER BY alias_norm",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (alias_norm, work_ids) = row?;
            let ids: Vec<String> = work_ids.split(',').map(|s| s.to_string()).collect();
            alias_conflicts.push(AliasConflict {
                alias_norm,
                work_ids: ids,
            });
        }
    }

    let model = check_model(cfg, &mut issues);

    let semantic_stats = semantic::summary(&conn).ok();
    if let Some(stats) = &semantic_stats {
        if stats.chunks == 0 {
            issues.push(Issue::info(
                "semantic-index",
                "semantic index not built; run `paperlit reindex --semantic`",
            ));
        } else if let Ok(model_dir) = semantic::resolve_model_dir(cfg.model_dir.as_deref()) {
            if let Ok(Some(mismatch)) = semantic::index_model_matches(&conn, &model_dir) {
                issues.push(Issue::warning("semantic-index", mismatch));
            }
        } else {
            issues.push(Issue::warning(
                "semantic-index",
                "chunks exist but the model directory is unavailable",
            ));
        }
    }

    let warnings = missing_text.len()
        + orphan_files.len()
        + duplicate_hashes.len()
        + alias_conflicts.len()
        + issues.iter().filter(|i| i.severity == "warning").count();
    let errors = issues.iter().filter(|i| i.severity == "error").count();
    Ok(DoctorReport {
        ok: errors == 0,
        schema_version: version,
        expected_schema_version: SCHEMA_VERSION,
        data_dir: cfg.data_dir.clone(),
        db_path: cfg.db_path(),
        issues,
        missing_text,
        orphan_files,
        duplicate_hashes,
        alias_conflicts,
        model,
        semantic: semantic_stats,
        warnings,
        errors,
    })
}

fn duplicate_hashes(conn: &rusqlite::Connection) -> Result<Vec<DuplicateHash>> {
    let mut stmt = conn.prepare("SELECT sha256, bytes, path FROM files ORDER BY sha256, path")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    let mut grouped: BTreeMap<String, (i64, Vec<PathBuf>)> = BTreeMap::new();
    for row in rows {
        let (sha, bytes, path) = row?;
        grouped
            .entry(sha)
            .or_insert((bytes, Vec::new()))
            .1
            .push(PathBuf::from(path));
    }
    Ok(grouped
        .into_iter()
        .filter(|(_, (_, paths))| paths.len() > 1)
        .map(|(sha256, (bytes, paths))| DuplicateHash {
            sha256,
            bytes,
            paths,
        })
        .collect())
}

fn check_model(cfg: &Config, issues: &mut Vec<Issue>) -> Option<ModelStatus> {
    let status = model_status(cfg)?;
    if !status.ok {
        let missing: Vec<&String> = status
            .files
            .iter()
            .filter(|(_, present)| !**present)
            .map(|(name, _)| name)
            .collect();
        issues.push(Issue::error(
            "model",
            format!(
                "{} is missing {}",
                status.dir.display(),
                missing
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    } else if let Ok(info) = semantic::model_info(cfg.model_dir.as_deref()) {
        if info.ok {
            issues.push(Issue::info("model", "files present; SHA-256 verified"));
        } else {
            for problem in info.problems {
                issues.push(Issue::error("model", problem));
            }
        }
    }
    Some(status)
}

fn model_status(cfg: &Config) -> Option<ModelStatus> {
    let dir = semantic::resolve_model_dir(cfg.model_dir.as_deref())
        .ok()?
        .dir;
    let mut files = BTreeMap::new();
    files.insert("model.onnx".to_string(), dir.join("model.onnx").exists());
    files.insert(
        "tokenizer.json".to_string(),
        dir.join("tokenizer.json").exists(),
    );
    files.insert("model.json".to_string(), dir.join("model.json").exists());
    files.insert("LICENSE".to_string(), dir.join("LICENSE").exists());
    let ok = files.values().all(|v| *v);
    Some(ModelStatus {
        dir,
        ok,
        files,
        detail: if ok {
            "present".into()
        } else {
            "incomplete".into()
        },
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct StatsReport {
    pub schema_version: i64,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub db_bytes: u64,
    pub works: i64,
    pub paper_works: i64,
    pub note_works: i64,
    pub by_status: BTreeMap<String, i64>,
    pub by_kind: BTreeMap<String, i64>,
    pub files: i64,
    pub by_role: BTreeMap<String, i64>,
    pub by_text_status: BTreeMap<String, i64>,
    pub duplicate_hash_groups: usize,
    pub aliases: i64,
    pub authors: i64,
    pub events: i64,
    pub chunks: i64,
    pub coverage: Option<f64>,
    pub semantic: Option<SemanticStats>,
    pub model: Option<ModelStatus>,
}

impl StatsReport {
    pub fn human(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("paperlit stats ({})\n", self.db_path.display()));
        out.push_str(&format!(
            "  works: {} ({} paper, {} note)\n",
            self.works, self.paper_works, self.note_works
        ));
        out.push_str(&format!(
            "  files: {}  aliases: {}  authors: {}  events: {}\n",
            self.files, self.aliases, self.authors, self.events
        ));
        out.push_str(&format!("  by role: {}\n", fmt_map(&self.by_role)));
        out.push_str(&format!(
            "  text status: {}\n",
            fmt_map(&self.by_text_status)
        ));
        out.push_str(&format!(
            "  duplicate hash groups: {}  db: {} bytes\n",
            self.duplicate_hash_groups, self.db_bytes
        ));
        match (&self.semantic, self.coverage) {
            (Some(s), Some(c)) => out.push_str(&format!(
                "  semantic: {} works indexed, {} files, {} chunks, coverage {:.1}%\n",
                s.works_indexed,
                s.files_indexed,
                s.chunks,
                c * 100.0
            )),
            _ => out.push_str("  semantic: not built (run `paperlit reindex --semantic`)\n"),
        }
        if let Some(m) = &self.model {
            out.push_str(&format!("  model: {} ({})\n", m.dir.display(), m.detail));
        }
        out
    }
}

fn fmt_map(map: &BTreeMap<String, i64>) -> String {
    map.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn stats(cfg: &Config) -> Result<StatsReport> {
    let Some(conn) = open_optional_readonly(&cfg.db_path())? else {
        return Err(unavailable(
            "catalog not initialized; run `paperlit init` and `paperlit ingest [PATH]`",
        ));
    };
    let scalar =
        |sql: &str| -> Result<i64> { Ok(conn.query_row(sql, [], |r| r.get::<_, i64>(0))?) };
    let group = |sql: &str| -> Result<BTreeMap<String, i64>> {
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        let mut map = BTreeMap::new();
        for row in rows {
            let (k, v) = row?;
            map.insert(k, v);
        }
        Ok(map)
    };
    let duplicate_hash_groups = duplicate_hashes(&conn)?.len() as i64;
    let semantic = semantic::summary(&conn).ok();
    let works = scalar("SELECT count(*) FROM works WHERE status <> 'archived'")?;
    let db_bytes = fs::metadata(cfg.db_path()).map(|m| m.len()).unwrap_or(0);
    Ok(StatsReport {
        schema_version: schema_version(&conn)?,
        data_dir: cfg.data_dir.clone(),
        db_path: cfg.db_path(),
        db_bytes,
        works,
        paper_works: scalar(
            "SELECT count(*) FROM works WHERE status <> 'archived' AND kind='paper'",
        )?,
        note_works: scalar(
            "SELECT count(*) FROM works WHERE status <> 'archived' AND kind='note'",
        )?,
        by_status: group("SELECT status, count(*) FROM works GROUP BY status")?,
        by_kind: group("SELECT kind, count(*) FROM works GROUP BY kind")?,
        files: scalar("SELECT count(*) FROM files")?,
        by_role: group("SELECT role, count(*) FROM files GROUP BY role")?,
        by_text_status: group("SELECT text_status, count(*) FROM files GROUP BY text_status")?,
        duplicate_hash_groups: duplicate_hash_groups as usize,
        aliases: scalar("SELECT count(*) FROM aliases")?,
        authors: scalar("SELECT count(*) FROM authors")?,
        events: scalar("SELECT count(*) FROM events")?,
        chunks: scalar("SELECT count(*) FROM chunks")?,
        coverage: semantic.as_ref().map(|s| s.coverage),
        semantic,
        model: model_status(cfg),
    })
}

#[derive(Debug, Clone, Default)]
pub struct LinkOptions {
    pub title: Option<String>,
    pub doi: Option<String>,
    pub arxiv: Option<String>,
    pub aliases: Vec<String>,
    pub file: Option<PathBuf>,
}

pub fn link(cfg: &Config, work_id: &str, opts: &LinkOptions) -> Result<Work> {
    let Some(mut conn) = open_optional_rw(&cfg.db_path())? else {
        return Err(unavailable(
            "catalog not initialized; run `paperlit init` and `paperlit ingest [PATH]`",
        ));
    };
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM works WHERE work_id=?1)",
        params![work_id],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(not_found(format!("work {work_id} not found")));
    }

    let tx = conn.transaction()?;
    let ts = now();
    let mut detail = serde_json::Map::new();

    // Fixing a bad extracted title (e.g. "arXiv preprint") is an explicit
    // metadata edit: keep the old title as an alias so it stays searchable.
    if let Some(raw) = &opts.title {
        let title = raw.trim();
        if title.is_empty() {
            anyhow::bail!("title must not be empty");
        }
        let old: String = tx.query_row(
            "SELECT title FROM works WHERE work_id=?1",
            params![work_id],
            |r| r.get(0),
        )?;
        tx.execute(
            "UPDATE works SET title=?2, title_norm=?3, updated_at=?4 WHERE work_id=?1",
            params![work_id, title, text::normalize(title), ts],
        )?;
        insert_alias(&tx, work_id, title, "title")?;
        if !old.trim().is_empty() && text::normalize(&old) != text::normalize(title) {
            insert_alias(&tx, work_id, &old, "title-old")?;
            detail.insert("old_title".into(), serde_json::Value::String(old));
        }
        detail.insert("title".into(), serde_json::Value::String(title.into()));
    }

    if let Some(raw) = &opts.doi {
        let doi = text::normalize_doi(raw);
        if !doi.starts_with("10.") {
            return Err(anyhow::anyhow!("not a DOI: {raw}"));
        }
        let owner: Option<String> = tx
            .query_row(
                "SELECT work_id FROM works WHERE doi_norm=?1 AND work_id<>?2",
                params![doi, work_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(owner) = owner {
            anyhow::bail!("DOI {doi} already belongs to {owner}");
        }
        tx.execute(
            "UPDATE works SET doi=?2, doi_norm=?3, updated_at=?4 WHERE work_id=?1",
            params![work_id, doi, doi, ts],
        )?;
        insert_alias(&tx, work_id, &doi, "doi")?;
        detail.insert("doi".into(), serde_json::Value::String(doi));
    }

    if let Some(raw) = &opts.arxiv {
        let arxiv = text::normalize_arxiv(raw);
        let owner: Option<String> = tx
            .query_row(
                "SELECT work_id FROM works WHERE arxiv_norm=?1 AND work_id<>?2",
                params![arxiv, work_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(owner) = owner {
            anyhow::bail!("arXiv {arxiv} already belongs to {owner}");
        }
        tx.execute(
            "UPDATE works SET arxiv_id=?2, arxiv_norm=?3, updated_at=?4 WHERE work_id=?1",
            params![work_id, arxiv, arxiv, ts],
        )?;
        insert_alias(&tx, work_id, &arxiv, "arxiv")?;
        detail.insert("arxiv".into(), serde_json::Value::String(arxiv));
    }

    for alias in &opts.aliases {
        if !alias.trim().is_empty() {
            insert_alias(&tx, work_id, alias.trim(), "alias")?;
        }
    }
    if !opts.aliases.is_empty() {
        detail.insert(
            "aliases".into(),
            serde_json::Value::Array(
                opts.aliases
                    .iter()
                    .map(|a| serde_json::Value::String(a.clone()))
                    .collect(),
            ),
        );
    }

    if let Some(path) = &opts.file {
        if !path.is_file() {
            anyhow::bail!("file {} does not exist", path.display());
        }
        let canonical = fs::canonicalize(path)?;
        let (sha256, bytes) = sha256_file(&canonical)?;
        let role = role_for_path(&canonical);
        let existing: Option<(String, String)> = tx
            .query_row(
                "SELECT file_id, work_id FROM files WHERE path=?1",
                params![canonical.to_string_lossy()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((_, owner)) = &existing {
            if owner != work_id {
                anyhow::bail!(
                    "file {} is already attached to {owner}",
                    canonical.display()
                );
            }
        }
        let text_status = if role == Role::Pdf {
            "missing"
        } else {
            "available"
        };
        match existing {
            Some((file_id, _)) => {
                tx.execute(
                    "UPDATE files SET sha256=?2, bytes=?3, text_status=?4,
                        version=version+1, added_at=?5 WHERE file_id=?1",
                    params![file_id, sha256, bytes, text_status, ts],
                )?;
            }
            None => {
                tx.execute(
                    "INSERT INTO files(file_id, work_id, role, path, sha256, bytes,
                        text_status, version, added_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8)",
                    params![
                        file_id_for_path(&canonical),
                        work_id,
                        role.as_str(),
                        canonical.to_string_lossy(),
                        sha256,
                        bytes,
                        text_status,
                        ts
                    ],
                )?;
            }
        }
        detail.insert(
            "file".into(),
            serde_json::Value::String(canonical.to_string_lossy().to_string()),
        );
    }

    record_event(
        &tx,
        "link",
        Some(work_id),
        &serde_json::Value::Object(detail),
    )?;
    tx.commit()?;
    db::rebuild_fts(&conn)?;
    load_work(&conn, work_id)?.ok_or_else(|| not_found(format!("work {work_id} disappeared")))
}

pub(crate) fn insert_alias(
    conn: &rusqlite::Connection,
    work_id: &str,
    alias: &str,
    kind: &str,
) -> Result<()> {
    let norm = text::normalize(alias);
    if norm.is_empty() {
        return Ok(());
    }
    conn.execute(
        "INSERT OR IGNORE INTO aliases(work_id, alias, alias_norm, kind)
         VALUES (?1, ?2, ?3, ?4)",
        params![work_id, alias, norm, kind],
    )?;
    Ok(())
}

fn role_for_path(path: &std::path::Path) -> Role {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("pdf") => Role::Pdf,
        Some("md") | Some("markdown") => {
            if path
                .components()
                .any(|c| c.as_os_str() == "notes" || c.as_os_str() == "inbox")
            {
                Role::Note
            } else {
                Role::Md
            }
        }
        _ => Role::Note,
    }
}
