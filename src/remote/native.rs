//! Literature adapters ported from alphaXiv/OpenResearch v0.2.27, src/client.rs
//! and src/commands/{discover,paper}.rs. See LICENSE-OpenResearch.
use std::{env, time::Duration};

use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;

use super::{
    default_url, json_pdf_url, parse_discover_item, parse_paper_text, pubmed, RemoteResult,
    HTTP_USER_AGENT,
};
use crate::error::{fail, not_found, ExitCodeErr};

#[derive(Clone, Copy, PartialEq)]
enum Service {
    Alpha,
    Web,
    OpenAlex,
    Bio,
    PubMed,
}

fn setting(key: &str) -> Option<String> {
    env::var(key).ok().filter(|s| !s.trim().is_empty())
}

impl Service {
    fn get(self, path: &str, params: &[(&str, &str)]) -> Result<String> {
        let (var, host) = match self {
            Self::Alpha => ("ALPHAXIV_API_URL", "https://api.alphaxiv.org"),
            Self::Web => ("ALPHAXIV_WEB_URL", "https://www.alphaxiv.org"),
            Self::OpenAlex => ("OPENALEX_API_URL", "https://api.openalex.org"),
            Self::Bio => ("BIORXIV_API_URL", "https://api.biorxiv.org"),
            Self::PubMed => (
                "PUBMED_API_URL",
                "https://eutils.ncbi.nlm.nih.gov/entrez/eutils",
            ),
        };
        let base = setting(var).unwrap_or_else(|| host.into());
        let url = format!("{}{path}", base.trim_end_matches('/'));
        let mut config = ureq::Agent::config_builder()
            .user_agent(HTTP_USER_AGENT)
            .timeout_global(Some(Duration::from_secs(45)))
            .http_status_as_error(false);
        if url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:") {
            config = config.proxy(None);
        }
        let agent = ureq::Agent::new_with_config(config.build());
        for attempt in 1..=3 {
            let mut req = agent.get(&url).query_pairs(params.iter().copied());
            match self {
                Self::OpenAlex => {
                    if let Some(mail) = setting("OPENALEX_MAILTO") {
                        req = req.query("mailto", mail);
                    }
                    if let Some(key) = setting("OPENALEX_API_KEY") {
                        req = req.header("Authorization", format!("Bearer {key}"));
                    }
                }
                Self::PubMed => {
                    req = req.query("db", "pubmed").query("tool", "orx").query(
                        "email",
                        setting("NCBI_EMAIL")
                            .as_deref()
                            .unwrap_or("orx@alphaxiv.org"),
                    );
                }
                _ => {}
            }
            let mut res = req
                .call()
                .with_context(|| format!("{var} request failed"))?;
            let status = res.status();
            if status.is_success() {
                return Ok(res
                    .body_mut()
                    .with_config()
                    .limit(16 * 1024 * 1024)
                    .read_to_string()?);
            }
            if status == 404 && params.is_empty() {
                return Err(not_found(format!("{var}: no record for {path}")));
            }
            if status == 429 && attempt < 3 {
                let delay = res
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(attempt);
                if delay <= 5 {
                    drop(res);
                    std::thread::sleep(Duration::from_secs(delay));
                    continue;
                }
            }
            bail!("{var}: HTTP {status}");
        }
        unreachable!()
    }

    fn json(self, path: &str, params: &[(&str, &str)]) -> Result<Value> {
        serde_json::from_str(&self.get(path, params)?).context("invalid remote JSON")
    }
}

fn remote_error(e: anyhow::Error) -> anyhow::Error {
    if e.is::<ExitCodeErr>() {
        e
    } else {
        fail(5, format!("{e:#}"))
    }
}

pub(super) fn discover(strategy: &str, query: &str, limit: usize) -> Result<Vec<RemoteResult>> {
    search(strategy, query, limit.clamp(1, 200)).map_err(remote_error)
}

fn search(strategy: &str, query: &str, limit: usize) -> Result<Vec<RemoteResult>> {
    let count = limit.to_string();
    match strategy {
        "cnki" => super::cnki::search(query, limit),
        "keyword" | "embedding" => {
            let path = format!("/search/v2/paper/discover/{strategy}");
            let body = Service::Alpha.json(&path, &[("q", query), ("prioritize", "default")])?;
            let rows = body.as_array().context("expected alphaXiv hit array")?;
            rows.iter()
                .take(limit)
                .map(|v| {
                    parse_discover_item(v, "alphaxiv")
                        .filter(|r| !r.title.is_empty() && !r.id.is_empty())
                        .context("invalid alphaXiv hit")
                })
                .collect()
        }
        "openalex" | "biorxiv" => {
            const FIELDS: &str =
                "id,doi,title,publication_date,cited_by_count,abstract_inverted_index,authorships,best_oa_location";
            let mut params = vec![("search", query), ("per_page", &count), ("select", FIELDS)];
            if strategy == "biorxiv" {
                params.push(("filter", "primary_location.source.id:S4306402567"));
            }
            let body = Service::OpenAlex.json("/works", &params)?;
            let rows = body["results"]
                .as_array()
                .context("expected OpenAlex results")?;
            rows.iter()
                .take(limit)
                .map(|v| openalex(v, strategy, None))
                .collect()
        }
        "pubmed" => {
            let params = [
                ("term", query),
                ("retmode", "json"),
                ("retmax", &count),
                ("sort", "relevance"),
            ];
            let body = Service::PubMed.json("/esearch.fcgi", &params)?;
            let result = &body["esearchresult"];
            if let Some(err) = result["ERROR"].as_str() {
                bail!("PubMed: {err}");
            }
            let ids = result["idlist"]
                .as_array()
                .context("expected PubMed idlist")?
                .iter()
                .take(limit)
                .map(|id| id.as_str().context("invalid PMID"))
                .collect::<Result<Vec<_>>>()?;
            if ids.is_empty() {
                return Ok(vec![]);
            }
            pubmed_records(&ids.join(","))
        }
        other => {
            let message = format!("unknown remote strategy {other:?}; use keyword, embedding, openalex, biorxiv, pubmed, or cnki");
            Err(fail(2, message))
        }
    }
}

pub(super) fn fetch_paper(source: &str, id: &str) -> Result<RemoteResult> {
    let result = match source {
        "cnki" => super::cnki::detail(id),
        "alphaxiv" => alpha_paper(id),
        "openalex" => openalex_paper(id),
        "biorxiv" => bio_paper(id),
        "pubmed" => pubmed_records(id).and_then(|rows| {
            rows.into_iter()
                .find(|r| r.id == id)
                .ok_or_else(|| not_found(format!("unknown PMID {id}")))
        }),
        _ => Err(fail(2, "unknown paper source")),
    };
    result.map_err(remote_error)
}

/// `2401.12345v2` → `2401.12345`; alphaXiv lookups want the versionless id.
/// Like alphaXiv, a `v` after a dash is part of the name: `2610.deepseek-v4` stays.
pub(crate) fn versionless_id(paper_id: &str) -> &str {
    paper_id
        .rfind('v')
        .filter(|&i| i > 0 && paper_id.as_bytes()[i - 1] != b'-' && !paper_id[i + 1..].is_empty())
        .filter(|&i| paper_id[i + 1..].chars().all(|c| c.is_ascii_digit()))
        .map_or(paper_id, |i| &paper_id[..i])
}

/// `https://doi.org/10.1101/x` / `doi:10.1101/x` → `10.1101/x`.
fn strip_doi_prefix(doi: &str) -> &str {
    doi.strip_prefix("https://doi.org/")
        .or_else(|| doi.strip_prefix("http://doi.org/"))
        .or_else(|| doi.strip_prefix("doi:"))
        .unwrap_or(doi)
}

/// Rebuild abstract text from OpenAlex's `abstract_inverted_index` (token →
/// positions).
fn reconstruct_abstract(index: &std::collections::HashMap<String, Vec<i64>>) -> String {
    let mut positioned: Vec<(i64, &str)> = Vec::new();
    for (token, positions) in index {
        for &p in positions {
            positioned.push((p, token.as_str()));
        }
    }
    positioned.sort_by_key(|(p, _)| *p);
    positioned
        .into_iter()
        .map(|(_, t)| t)
        .collect::<Vec<_>>()
        .join(" ")
}

fn encode_path(s: &str) -> String {
    s.split('/')
        .map(urlencoding::encode)
        .collect::<Vec<_>>()
        .join("/")
}

fn alpha_paper(id: &str) -> Result<RemoteResult> {
    // As in orx, keep the requested revision for the document. Only the
    // feed and the public landing page are keyed by the versionless id.
    let path = encode_path(id);
    let md = match Service::Web.get(&format!("/overview/{path}.md"), &[]) {
        Err(e) if crate::error::exit_code(&e) == 3 => {
            Service::Web.get(&format!("/abs/{path}.md"), &[])?
        }
        r => r?,
    };
    ensure!(
        !md.trim().is_empty()
            && !md
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("<!doctype html"),
        "invalid alphaXiv markdown"
    );
    let bare = versionless_id(id);
    let mut report = format!("alphaXiv: {}\n", default_url("alphaxiv", bare));
    if let Ok(feed) = Service::Alpha.json(
        "/papers/v3/feed",
        &[
            ("universalId", bare),
            ("pageNum", "0"),
            ("pageSize", "1"),
            ("sort", "Hot"),
            ("interval", "All time"),
        ],
    ) {
        if let Some(repo) = feed["papers"][0]["github_url"].as_str() {
            report.push_str(&format!("GitHub: {repo}\n"));
        }
    }
    report.push('\n');
    report.push_str(&md);
    let mut r = RemoteResult::new("alphaxiv", id);
    parse_paper_text(&mut r, &report);
    r.report = Some(report);
    Ok(r)
}

fn openalex(v: &Value, source: &str, requested: Option<&str>) -> Result<RemoteResult> {
    let doi = v["doi"].as_str().map(strip_doi_prefix);
    let wid = v["id"].as_str().and_then(|s| s.rsplit('/').next());
    ensure!(
        doi.is_some() || wid.is_some() || v["title"].is_string(),
        "invalid OpenAlex record"
    );
    let id = requested.or(doi).or(wid).context("missing OpenAlex id")?;
    let mut r = RemoteResult::new(source, id);
    r.title = v["title"].as_str().unwrap_or_default().into();
    r.doi = doi
        .or_else(|| id.starts_with("10.").then_some(id))
        .map(str::to_owned);
    r.authors = v["authorships"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["author"]["display_name"].as_str().map(str::to_owned))
        .collect();
    r.published = string(v, "publication_date");
    r.citations = v["cited_by_count"].as_i64();
    r.pdf_url = json_pdf_url(v);
    r.url = string(&v["best_oa_location"], "landing_page_url").or_else(|| string(v, "id"));
    let index: Option<std::collections::HashMap<String, Vec<i64>>> =
        serde_json::from_value(v["abstract_inverted_index"].clone())?;
    r.abstract_text = index.as_ref().map(reconstruct_abstract);
    r.finish_metadata("");
    Ok(r)
}

pub(super) fn openalex_paper(id: &str) -> Result<RemoteResult> {
    let selector = if id.starts_with("10.") {
        format!("doi:{}", encode_path(id))
    } else {
        encode_path(id)
    };
    let body = Service::OpenAlex.json(&format!("/works/{selector}"), &[])?;
    openalex(&body, "openalex", Some(id))
}

fn string(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().map(str::to_owned)
}

fn bio_paper(id: &str) -> Result<RemoteResult> {
    let body = Service::Bio.json(
        &format!("/details/biorxiv/{}/na/json", encode_path(id)),
        &[],
    )?;
    let row = body["collection"]
        .as_array()
        .context("expected bioRxiv collection")?
        .last()
        .ok_or_else(|| not_found(format!("unknown bioRxiv DOI {id}")))?;
    let mut r = RemoteResult::new("biorxiv", id);
    r.title = string(row, "title").context("missing bioRxiv title")?;
    r.doi = Some(string(row, "doi").unwrap_or_else(|| id.into()));
    r.authors = row["authors"]
        .as_str()
        .unwrap_or_default()
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    r.published = string(row, "date");
    r.abstract_text = string(row, "abstract");
    let version = row["version"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok())
        .or_else(|| row["version"].as_u64())
        .unwrap_or(1);
    r.pdf_url = Some(format!(
        "https://www.biorxiv.org/content/{}v{version}.full.pdf",
        encode_path(id)
    ));
    let mut extra = string(row, "category").unwrap_or_default();
    if let Some(doi) = row["published"]
        .as_str()
        .filter(|s| !s.is_empty() && *s != "NA")
    {
        extra.push_str(&format!("\nPublished: https://doi.org/{doi}"));
    }
    r.finish_metadata(&extra);
    Ok(r)
}

fn pubmed_records(ids: &str) -> Result<Vec<RemoteResult>> {
    let xml = Service::PubMed.get("/efetch.fcgi", &[("id", ids), ("retmode", "xml")])?;
    Ok(pubmed::parse_pubmed_articles(&xml)?
        .into_iter()
        .map(|a| {
            let mut r = RemoteResult::new("pubmed", &a.pmid);
            r.title = a.title;
            r.doi = a.doi;
            r.authors = a.authors;
            r.published = a.publication_date;
            r.abstract_text = Some(a.abstract_);
            let mut extra = a.journal;
            if let Some(pmc) = a.pmcid {
                extra.push_str(&format!(
                    "\nFull text: https://pmc.ncbi.nlm.nih.gov/articles/{pmc}/"
                ));
            }
            r.finish_metadata(&extra);
            r
        })
        .collect())
}

impl RemoteResult {
    fn finish_metadata(&mut self, extra: &str) {
        self.year = self
            .published
            .as_deref()
            .and_then(|d| d.get(..4)?.parse().ok());
        let url = self
            .url
            .get_or_insert_with(|| default_url(&self.source, &self.id));
        let mut text = format!(
            "# {}\n{}\n{}\n{url}\n",
            self.title,
            self.authors.join(", "),
            self.published.as_deref().unwrap_or_default()
        );
        if let Some(n) = self.citations {
            text.push_str(&format!("Citations: {n}\n"));
        }
        if let Some(doi) = &self.doi {
            text.push_str(&format!("DOI: https://doi.org/{doi}\n"));
        }
        if let Some(pdf) = &self.pdf_url {
            text.push_str(&format!("PDF: {pdf}\n"));
        }
        text.push_str(extra);
        text.push_str("\n\n");
        text.push_str(self.abstract_text.as_deref().unwrap_or_default());
        self.report = Some(text);
    }
}
