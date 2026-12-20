//! List queries fetch only headings. Resolve files and authors for the selected work.
use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::{
    config::Config,
    db,
    groups::{self, GroupSummary},
    model::Hit,
    query::{self, FindOptions},
    remote::{self, GrabResult, RemoteOptions, RemoteResult},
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
        Ok(hits.into_iter().map(Row::hit).collect())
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

pub(super) const SHELVES: [&str; 3] = ["精选文献", "远端缓存", "全部文献"];

pub(super) fn browse(cfg: &Config, shelf: usize, groups: &[GroupSummary]) -> Result<Vec<Row>> {
    let Some(conn) = db::open_optional_readonly(&cfg.db_path())? else {
        return Ok(vec![]);
    };
    let (filter, arg) = match shelf {
        0 => ("status = ?1", "curated"),
        1 => ("status = ?1", "remote-cache"),
        2 => ("status != ?1", "archived"),
        i => (
            "work_id IN (SELECT work_id FROM work_groups WHERE group_id=?1)",
            groups[i - SHELVES.len()].group_id.as_str(),
        ),
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT work_id,title,year FROM works WHERE {filter} ORDER BY title_norm,work_id"
    ))?;
    let rows = stmt.query_map([arg], |r| {
        Ok(Row {
            id: r.get(0)?,
            title: r.get(1)?,
            year: r.get(2)?,
            ..Default::default()
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[derive(Default)]
pub(super) struct Row {
    pub id: String,
    pub title: String,
    pub year: Option<i64>,
    pub remote: bool,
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
            remote: true,
            details: parts.join("\n"),
            note: body.join("\n\n"),
            ..Default::default()
        }
    }

    pub fn load(&mut self, cfg: &Config) -> Result<()> {
        if self.remote || !self.details.is_empty() {
            return Ok(());
        }
        let conn = db::open_optional_readonly(&cfg.db_path())?.context("文献库未初始化")?;
        let w = db::load_work(&conn, &self.id)?.context("文献已变动，请按 R 刷新")?;
        let mut parts = vec![
            format!("{}  {}", w.label(), w.status),
            w.origin,
            w.authors.join(", "),
        ];
        parts.extend(w.year.map(|y| y.to_string()));
        parts.extend(w.venue);
        parts.extend(w.doi.map(|doi| format!("DOI: {doi}")));
        parts.extend(w.arxiv_id.map(|id| format!("arXiv: {id}")));
        self.groups = w.groups;
        if !self.groups.is_empty() {
            parts.push(format!("分组: {}", self.groups.join(" · ")));
        }
        self.details = parts
            .into_iter()
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        self.files = w
            .files
            .into_iter()
            .filter(|f| matches!(f.role.as_str(), "pdf" | "md" | "note" | "remote-report"))
            .map(|f| (f.role, f.path))
            .collect();
        self.files.sort_by_key(|(role, _)| match role.as_str() {
            "pdf" => 0,
            "md" => 1,
            "note" => 2,
            _ => 3,
        });
        Ok(())
    }

    pub fn attach(&mut self, grab: GrabResult) {
        self.files.clear();
        if let Some(path) = grab.pdf {
            self.files.push(("pdf".into(), path));
        }
        if let Some(path) = grab.md {
            self.files.push(("md".into(), path));
        }
        self.files.push(("remote-report".into(), grab.report));
    }
}
