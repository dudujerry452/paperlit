//! List queries fetch only headings. Resolve files and authors for the selected work.
use std::{collections::HashSet, path::PathBuf};

use anyhow::{Context, Result};

use crate::{
    config::Config,
    db,
    groups::{self, GroupSummary},
    model::Hit,
    query::{self, FindOptions},
    remote::{self, RemoteOptions, RemoteResult},
    semantic::{self, SearchOptions},
};

pub(super) enum Search {
    Find,
    Semantic,
    Remote(String),
}

impl Search {
    pub fn label(&self) -> &str {
        match self {
            Self::Find => "精确",
            Self::Semantic => "语义",
            Self::Remote(source) => source,
        }
    }

    pub fn run(
        self,
        cfg: &Config,
        q: &str,
        cancel: &std::io::PipeReader,
        status: &mut Vec<String>,
    ) -> Result<Vec<Row>> {
        let hits = match self {
            Self::Find => query::find(
                cfg,
                q,
                &FindOptions {
                    all: false,
                    limit: 100,
                },
            )?,
            Self::Semantic => semantic::search(
                cfg,
                q,
                &SearchOptions {
                    limit: 50,
                    model_dir: cfg.model_dir.clone(),
                },
            )?,
            Self::Remote(strategy) => {
                let opts = RemoteOptions {
                    strategy,
                    limit: 30,
                    source: None,
                };
                return Ok(remote::remote_with_status(q, &opts, Some(cancel), |line| {
                    status.push(line)
                })?
                .into_iter()
                .map(Row::remote)
                .collect());
            }
        };
        let mut rows: Vec<_> = hits.into_iter().map(Row::hit).collect();
        if let Some(conn) = db::open_optional_readonly(&cfg.db_path())? {
            mark_favorites(&conn, &mut rows)?;
        }
        Ok(rows)
    }
}

pub(super) fn groups(cfg: &Config) -> Result<Vec<GroupSummary>> {
    if let Some(conn) = db::open_optional_readonly(&cfg.db_path())? {
        if db::table_exists(&conn, "groups")? {
            return groups::list_in(&conn);
        }
    }
    Ok(vec![])
}

pub(super) const SHELVES: [&str; 4] = ["本地文献库", "精选文献", "远端缓存", "# 未分组"];
pub(super) const FAVORITES: usize = 1;
pub(super) const CACHE: usize = 2;
pub(super) const UNGROUPED: usize = 3;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Location {
    Remote,
    Cache,
    #[default]
    Local,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Save {
    Cache,
    Local,
    LocalFavorite,
}

// This tag is independent of works.status, origin and the search indexes.
const FAVORITE_TAG: &str = "paperlit:favorite";

fn mark_favorites(conn: &rusqlite::Connection, rows: &mut [Row]) -> Result<()> {
    let mut stmt = conn.prepare("SELECT work_id FROM tags WHERE tag=?1")?;
    let ids = stmt
        .query_map([FAVORITE_TAG], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<HashSet<_>>>()?;
    for row in rows {
        row.favorite = ids.contains(&row.id);
    }
    Ok(())
}

pub(super) fn set_favorite(cfg: &Config, id: &str, favorite: bool) -> Result<()> {
    let mut conn = db::open_optional_rw(&cfg.db_path())?.context("文献库未初始化")?;
    let tx = conn.transaction()?;
    let sql = if favorite {
        "INSERT OR IGNORE INTO tags(work_id,tag) VALUES (?1,?2)"
    } else {
        "DELETE FROM tags WHERE work_id=?1 AND tag=?2"
    };
    if tx.execute(sql, [id, FAVORITE_TAG])? != 0 {
        db::record_event(
            &tx,
            "favorite",
            Some(id),
            &serde_json::json!({"enabled": favorite}),
        )?;
    }
    tx.commit()?;
    Ok(())
}

// Unlike a Markdown note attachment, a short remark belongs to the work itself.
fn remark(conn: &rusqlite::Connection, id: &str) -> Result<String> {
    conn.query_row(
        "SELECT coalesce((SELECT value FROM meta WHERE key='remark:' || work_id), '')
         FROM works WHERE work_id=?1 AND status IN ('curated','remote-cache')",
        [id],
        |r| r.get(0),
    )
    .context("文献已变动，请按 R 刷新")
}

pub(super) fn set_remark(cfg: &Config, row: &Row, value: &str) -> Result<()> {
    let mut conn = db::open_optional_rw(&cfg.db_path())?.context("文献库未初始化")?;
    let tx = conn.transaction()?;
    anyhow::ensure!(
        remark(&tx, &row.id)? == row.remark,
        "备注已变动，请按 Esc 后按 R 刷新"
    );
    if value != row.remark {
        let key = format!("remark:{}", row.id);
        if value.is_empty() {
            tx.execute("DELETE FROM meta WHERE key=?1", [&key])?;
        } else {
            tx.execute(
                "INSERT OR REPLACE INTO meta(key,value) VALUES(?1,?2)",
                [key.as_str(), value],
            )?;
        }
        db::record_event(
            &tx,
            "remark",
            Some(&row.id),
            &serde_json::json!({"cleared": value.is_empty()}),
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn save(
    cfg: &Config,
    id: &str,
    from: Location,
    target: Save,
) -> Result<(Row, Vec<String>)> {
    let mut warnings = vec![];
    let work = match (from, target) {
        (Location::Remote, _) => {
            remote::promote_with_warnings(cfg, id, target != Save::Cache, |msg| warnings.push(msg))?
        }
        // A cache row already has a work_id and attachments. Never re-fetch them.
        (Location::Cache, Save::Local | Save::LocalFavorite) => remote::curate(cfg, id)?,
        (Location::Cache, Save::Cache) => anyhow::bail!("已在远端缓存 · i 加入本地文献库"),
        (Location::Local, _) => anyhow::bail!("已在本地文献库 · c 切换精选"),
    };
    if target == Save::LocalFavorite {
        set_favorite(cfg, &work.work_id, true)
            .with_context(|| format!("已入库 {}，但未能加入精选", work.work_id))?;
    }
    let mut row = Row {
        id: work.work_id,
        title: work.title,
        year: work.year,
        location: Location::from_status(&work.status),
        ..Default::default()
    };
    let conn = db::open_optional_readonly(&cfg.db_path())?.context("文献库未初始化")?;
    mark_favorites(&conn, std::slice::from_mut(&mut row))?;
    Ok((row, warnings))
}

pub(super) fn browse(cfg: &Config, shelf: usize, groups: &[GroupSummary]) -> Result<Vec<Row>> {
    let Some(conn) = db::open_optional_readonly(&cfg.db_path())? else {
        return Ok(vec![]);
    };
    let (filter, arg) = match shelf {
        UNGROUPED if db::table_exists(&conn, "work_groups")? => (
            "status = ?1 AND NOT EXISTS (SELECT 1 FROM work_groups wg WHERE wg.work_id=works.work_id)",
            "curated",
        ),
        // Before the groups migration every local work is ungrouped.
        0 | UNGROUPED => ("status = ?1", "curated"),
        FAVORITES => ("status != ?1", "archived"),
        CACHE => ("status = ?1", "remote-cache"),
        i => (
            "work_id IN (SELECT work_id FROM work_groups WHERE group_id=?1)",
            groups[i - SHELVES.len()].group_id.as_str(),
        ),
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT work_id,title,year,status FROM works WHERE {filter} ORDER BY title_norm,work_id"
    ))?;
    let rows = stmt.query_map([arg], |r| {
        Ok(Row {
            id: r.get(0)?,
            title: r.get(1)?,
            year: r.get(2)?,
            location: Location::from_status(&r.get::<_, String>(3)?),
            ..Default::default()
        })
    })?;
    let mut rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    mark_favorites(&conn, &mut rows)?;
    if shelf == FAVORITES {
        rows.retain(|r| r.favorite);
    }
    Ok(rows)
}

impl Location {
    fn from_status(status: &str) -> Self {
        if status == "remote-cache" {
            Self::Cache
        } else {
            Self::Local
        }
    }
}

#[derive(Default)]
pub(super) struct Row {
    pub id: String,
    pub title: String,
    pub year: Option<i64>,
    pub location: Location,
    pub favorite: bool,
    pub remark: String,
    pub note: String,
    pub details: String,
    pub files: Vec<(String, PathBuf)>,
    pub groups: Vec<String>,
}

impl Row {
    fn hit(h: Hit) -> Self {
        let mut note = h.match_reason;
        if let Some(cov) = h.coverage {
            note.push_str(&format!("  ·  覆盖率 {:.0}%", 100. * cov));
        }
        if let Some(snippet) = h.snippet {
            note.push_str(&format!("\n\n{snippet}"));
        }
        Self {
            id: h.work_id,
            title: h.title,
            year: h.year,
            note,
            ..Default::default()
        }
    }

    fn remote(r: RemoteResult) -> Self {
        let mut parts = vec![format!("{}  未入库", r.label), r.authors.join(", ")];
        if r.matched_sources.len() > 1 {
            parts.push(r.match_labels());
        }
        parts.extend(r.published);
        parts.extend(r.url);
        parts.extend(r.doi);
        if let Some(n) = r.citations {
            parts.push(format!("引用 {n}"));
        }
        let mut body = r.snippets;
        if let Some(a) = r.abstract_text {
            body.insert(0, a);
        }
        Self {
            id: format!("{}:{}", r.source, r.id),
            title: r.title,
            year: r.year,
            location: Location::Remote,
            details: parts.join("\n"),
            note: body.join("\n\n"),
            ..Default::default()
        }
    }

    pub fn load(&mut self, cfg: &Config) -> Result<()> {
        if self.location == Location::Remote || !self.details.is_empty() {
            return Ok(());
        }
        let conn = db::open_optional_readonly(&cfg.db_path())?.context("文献库未初始化")?;
        let w = db::load_work(&conn, &self.id)?.context("文献已变动，请按 R 刷新")?;
        if matches!(w.status.as_str(), "curated" | "remote-cache") {
            self.remark = remark(&conn, &self.id)?;
        }
        let mut parts = vec![
            format!("{}  {}", w.label(), w.status),
            w.origin,
            w.authors.join(", "),
        ];
        parts.extend(w.year.map(|y| y.to_string()));
        parts.extend(w.venue);
        parts.extend(w.doi.map(|doi| format!("DOI: {doi}")));
        parts.extend(w.arxiv_id.map(|id| format!("arXiv: {id}")));
        if w.files
            .iter()
            .any(|f| f.role == "md" && f.text_quality.as_deref() == Some("regenerated"))
        {
            parts.push("MD: 重新生成版 · U 恢复上版".into());
        }
        if matches!(w.status.as_str(), "curated" | "remote-cache")
            && !w.files.iter().any(|f| f.role == "pdf")
        {
            let label = match remote::pdf_failure(&conn, &self.id)? {
                Some(failure) => format!("PDF: 缺少 · {}", failure.label()),
                None => "PDF: 缺少".into(),
            };
            parts.push(label);
        }
        self.groups = w.groups;
        if !self.groups.is_empty() {
            parts.push(format!("分组: {}", self.groups.join(" · ")));
        } else if w.status == "curated" {
            parts.push(format!("分组: {}", SHELVES[UNGROUPED]));
        }
        self.details = parts
            .into_iter()
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let mut files = w.files;
        files.sort_by_key(crate::read::priority);
        self.files = files
            .into_iter()
            .filter(|f| matches!(f.role.as_str(), "pdf" | "md" | "note" | "remote-report"))
            .map(|f| (f.role, f.path))
            .collect();
        self.files.sort_by_key(|(role, _)| match role.as_str() {
            "pdf" => 0,
            "md" | "remote-report" => 1,
            _ => 2,
        });
        Ok(())
    }
}
