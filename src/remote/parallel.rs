//! Federated discovery only. Explicit paper identifiers never fan out.
use std::{thread, time::Instant};

use anyhow::Result;
use serde::Serialize;

use super::{native, worker, RemoteResult};
use crate::{error::fail, text};

// One search per provider. Embedding is an alternative alphaXiv strategy.
const ALL: &[&str] = &["keyword", "openalex", "biorxiv", "pubmed", "cnki"];
pub const CHOICES: &[&str] = &[
    "keyword",
    "embedding",
    "openalex",
    "biorxiv",
    "pubmed",
    "cnki",
    "all",
];

pub(super) fn strategies(spec: &str) -> Result<Vec<&'static str>> {
    if spec.trim() == "all" {
        return Ok(ALL.to_vec());
    }
    let mut sources = Vec::new();
    for name in spec.split(',').map(str::trim) {
        let name = if name == "alphaxiv" { "keyword" } else { name };
        let Some(&s) = CHOICES.iter().find(|&&s| s == name && s != "all") else {
            return Err(fail(2, format!("invalid remote source {name:?}; use all alone or a comma-separated list: keyword, embedding, openalex, biorxiv, pubmed, cnki")));
        };
        if !sources.contains(&s) {
            sources.push(s);
        }
    }
    Ok(sources)
}

#[derive(Clone, Debug, Serialize)]
pub struct SourceMatch {
    pub strategy: &'static str,
    pub source: String,
    pub id: String,
}

pub(super) fn search(
    strategies: &[&'static str],
    query: &str,
    limit: usize,
    cancel: Option<&std::io::PipeReader>,
    mut status: impl FnMut(String),
) -> Result<Vec<RemoteResult>> {
    if let [strategy] = strategies {
        return worker::request(strategy, query, limit, false, cancel);
    }
    let limit = limit.clamp(1, 200);
    // Spawn all requests before joining. Join order, not network speed, determines ranking.
    let mut failures = Vec::new();
    let batches = thread::scope(|scope| {
        let jobs: Vec<_> = strategies
            .iter()
            .map(|&s| {
                (
                    s,
                    scope.spawn(move || {
                        let start = Instant::now();
                        let result = worker::request(s, query, limit, false, cancel);
                        (start.elapsed(), result)
                    }),
                )
            })
            .collect();
        let mut batches = Vec::new();
        for (s, job) in jobs {
            let (elapsed, result) = job
                .join()
                .unwrap_or_else(|_| (Default::default(), Err(fail(5, "search worker panicked"))));
            let ms = elapsed.as_millis();
            match result {
                Ok(rows) => {
                    status(format!("{s}: {} hits ({ms} ms)", rows.len()));
                    batches.push((s, rows));
                }
                Err(e) => {
                    let msg = if e.to_string().starts_with(&format!("{s}: timeout")) {
                        e.to_string()
                    } else {
                        format!("{s}: failed ({ms} ms): {e}")
                    };
                    failures.push(msg.clone());
                    status(msg);
                }
            }
        }
        batches
    });
    let results = merge(batches, limit);
    if results.is_empty() && !failures.is_empty() {
        return Err(fail(
            5,
            format!("search incomplete: {}", failures.join("; ")),
        ));
    }
    Ok(results)
}

struct Identity {
    doi: Option<String>,
    arxiv: Option<String>,
    // A title alone is insufficient, especially for editorials and translations.
    citation: Option<(String, i64, String)>,
}

impl Identity {
    fn of(r: &RemoteResult) -> Self {
        let citation = r.year.zip(r.authors.first()).and_then(|(year, author)| {
            let title = text::normalize(&r.title);
            let author = text::normalize(author);
            (!title.is_empty() && !author.is_empty()).then_some((title, year, author))
        });
        Self {
            doi: r
                .doi
                .as_deref()
                .map(text::normalize_doi)
                .filter(|s| !s.is_empty()),
            arxiv: r
                .arxiv_id
                .as_deref()
                .map(text::normalize_arxiv)
                .filter(|s| !s.is_empty())
                .map(|s| native::versionless_id(&s).to_owned()),
            citation,
        }
    }

    fn matches(&self, other: &Self) -> bool {
        if let (Some(a), Some(b)) = (&self.doi, &other.doi) {
            return a == b;
        }
        if let (Some(a), Some(b)) = (&self.arxiv, &other.arxiv) {
            return a == b;
        }
        self.citation.is_some() && self.citation == other.citation
    }
}

fn merge(batches: Vec<(&'static str, Vec<RemoteResult>)>, limit: usize) -> Vec<RemoteResult> {
    let mut streams: Vec<_> = batches
        .into_iter()
        .map(|(s, rows)| (s, rows.into_iter()))
        .collect();
    let mut kept: Vec<(Identity, RemoteResult)> = Vec::new();
    // Keep scanning after the global limit: later hits may add provenance to an earlier row.
    while streams.iter().any(|(_, rows)| rows.len() > 0) {
        for (strategy, rows) in &mut streams {
            let Some(mut row) = rows.next() else { continue };
            let key = Identity::of(&row);
            let reference = SourceMatch {
                strategy,
                source: row.source.clone(),
                id: row.id.clone(),
            };
            if let Some((identity, hit)) = kept
                .iter_mut()
                .find(|(k, r)| (r.source == row.source && r.id == row.id) || k.matches(&key))
            {
                if !hit
                    .matched_sources
                    .iter()
                    .any(|m| m.strategy == *strategy && m.id == row.id)
                {
                    hit.matched_sources.push(reference);
                }
                if hit.doi.is_none() {
                    hit.doi = row.doi;
                    identity.doi = key.doi;
                }
                if hit.arxiv_id.is_none() {
                    hit.arxiv_id = row.arxiv_id;
                    identity.arxiv = key.arxiv;
                }
                if hit.abstract_text.is_none() {
                    hit.abstract_text = row.abstract_text;
                }
            } else if kept.len() < limit {
                row.matched_sources.push(reference);
                kept.push((key, row));
            }
        }
    }
    kept.into_iter().map(|(_, r)| r).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_respects_ids_and_uses_author_year_for_weak_matches() {
        let row = |source, id, doi: Option<&str>, year| {
            let mut r = RemoteResult::new(source, id);
            r.title = "论文 Title".into();
            r.authors.push("王一".into());
            r.year = Some(year);
            r.doi = doi.map(String::from);
            r
        };
        let a = row("openalex", "W1", Some("https://doi.org/10.1000/ABC"), 2020);
        let b = row("pubmed", "1", Some("10.1000/abc"), 2021);
        let c = row("openalex", "W2", Some("10.1000/other"), 2020);
        let d = row("pubmed", "2", None, 2024);
        let mut e = row("alphaxiv", "new", None, 2020);
        e.title = "论文: title".into();
        let mut f = row("cnki", "diff", None, 2020);
        f.authors[0] = "王二".into();
        let rows = merge(
            vec![
                ("openalex", vec![a, c]),
                ("pubmed", vec![b, d]),
                ("keyword", vec![e]),
                ("cnki", vec![f]),
            ],
            10,
        );
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["W1", "diff", "W2", "2"]
        );
        assert_eq!(rows[0].matched_sources.len(), 3);
    }

    #[test]
    fn arxiv_versions_match_without_title_or_year() {
        let mut a = RemoteResult::new("alphaxiv", "2401.12345v1");
        a.arxiv_id = Some(a.id.clone());
        let mut b = RemoteResult::new("alphaxiv", "2401.12345v2");
        b.arxiv_id = Some(b.id.clone());
        let rows = merge(vec![("keyword", vec![a]), ("embedding", vec![b])], 10);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].matched_sources.len(), 2);
    }
}
