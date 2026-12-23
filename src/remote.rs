//! Native read-only retrieval; only explicit promote writes to the catalog.
mod cnki;
pub(crate) use pdf::fetch_pdf_worker;
pub use pdf::refetch_pdf;
pub(crate) use pdf::{pdf_failure, reason_of, PdfFetchReport};
mod native;
mod parallel;
mod pdf;
mod worker;
pub use parallel::{SourceMatch, CHOICES};
pub(crate) use worker::source_worker;
mod pubmed;
use native::fetch_paper;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use regex::Regex;
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use serde_json::Value;

use crate::config::Config;
use crate::convert::{self, write_atomic, ConvertOptions, ConvertedText};
use crate::db::{self, file_id_for_path, load_work, now, open_optional_rw, record_event};
use crate::error::{fail, not_found, unavailable};
use crate::metadata::sha256_file;
use crate::model::{Citation, Work};
use crate::text;

const SOURCES: &[&str] = &["alphaxiv", "openalex", "biorxiv", "pubmed", "cnki"];

#[derive(Debug, Clone)]
pub struct RemoteOptions {
    pub strategy: String,
    pub limit: usize,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct RemoteResult {
    pub source: String,
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub venue: Option<String>,
    #[serde(flatten)]
    pub citation: Citation,
    pub year: Option<i64>,
    pub published: Option<String>,
    pub doi: Option<String>,
    pub arxiv_id: Option<String>,
    pub url: Option<String>,
    #[serde(rename = "abstract")]
    pub abstract_text: Option<String>,
    pub snippets: Vec<String>,
    pub votes: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub citations: Option<i64>,
    #[serde(skip)]
    pdf_url: Option<String>,
    #[serde(skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    pub matched_sources: Vec<SourceMatch>,
    pub provenance: String,
    pub label: String,
    #[serde(skip)]
    pub report: Option<String>,
}

impl RemoteResult {
    pub(crate) fn match_labels(&self) -> String {
        self.matched_sources
            .iter()
            .map(|m| format!("{}:{} ({})", m.source, m.id, m.strategy))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn new(source: &str, id: &str) -> Self {
        let label = format!("[REMOTE·{source}]");
        Self {
            source: source.to_string(),
            id: id.to_string(),
            title: String::new(),
            authors: Vec::new(),
            venue: None,
            citation: Citation::default(),
            year: None,
            published: None,
            doi: None,
            arxiv_id: None,
            url: None,
            abstract_text: None,
            snippets: Vec::new(),
            votes: None,
            citations: None,
            pdf_url: None,
            matched_sources: Vec::new(),
            provenance: format!("remote:{source}:{id}"),
            label,
            report: None,
        }
    }
}

pub(crate) fn canonical_source(raw: &str) -> Result<String> {
    let strategies = parallel::strategies(raw)?;
    Ok(if raw.trim() == "all" {
        "all".into()
    } else {
        strategies.join(",")
    })
}

pub fn remote(query: &str, opts: &RemoteOptions) -> Result<Vec<RemoteResult>> {
    remote_with_status(query, opts, None, |line| eprintln!("[remote] {line}"))
}

pub(crate) fn remote_with_status(
    query: &str,
    opts: &RemoteOptions,
    cancel: Option<&std::io::PipeReader>,
    status: impl FnMut(String),
) -> Result<Vec<RemoteResult>> {
    let query = query.trim();
    if query.is_empty() {
        return Err(fail(2, "empty remote query"));
    }
    let strategies = parallel::strategies(&opts.strategy)?;
    if opts.source.as_deref() == Some("cnki")
        && !query.starts_with("cnki:")
        && cnki::journal_id(query).is_none()
    {
        return worker::request("cnki", query, opts.limit, false, cancel);
    }
    if let Some((source, id)) = parse_remote_ref(query) {
        let source = opts
            .source
            .clone()
            .filter(|s| SOURCES.contains(&s.as_str()))
            .unwrap_or_else(|| source.unwrap_or_else(|| detect_source(&id)));
        return worker::request(&source, &id, opts.limit, true, cancel);
    }
    parallel::search(&strategies, query, opts.limit, cancel, status)
}

fn parse_discover_item(item: &Value, strategy: &str) -> Option<RemoteResult> {
    let id = item
        .get("id")
        .and_then(|v| v.as_str())
        .or_else(|| item.get("paperId").and_then(|v| v.as_str()))?
        .to_string();
    let mut r = RemoteResult::new(strategy, &id);
    r.title = item
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    r.abstract_text = item
        .get("abstract")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    r.published = item
        .get("publicationDate")
        .or_else(|| item.get("published"))
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    r.year = item.get("year").and_then(|v| v.as_i64()).or_else(|| {
        r.published
            .as_deref()
            .and_then(|d| d.get(0..4)?.parse().ok())
    });
    r.doi = item
        .get("doi")
        .and_then(Value::as_str)
        .map(text::normalize_doi)
        .filter(|d| !d.is_empty());
    r.votes = item.get("votes").and_then(|v| v.as_i64());
    r.url = item
        .get("url")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
        .or_else(|| Some(default_url(strategy, &id)));
    r.authors = item
        .get("authors")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    a.as_str().map(ToOwned::to_owned).or_else(|| {
                        a.get("name")
                            .and_then(|n| n.as_str())
                            .map(ToOwned::to_owned)
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    r.snippets = item
        .get("snippets")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|s| {
                    s.as_str().map(ToOwned::to_owned).or_else(|| {
                        s.get("snippet")
                            .and_then(|x| x.as_str())
                            .map(ToOwned::to_owned)
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if is_arxiv_id(&r.id) {
        r.arxiv_id = Some(text::normalize_arxiv(&r.id));
    }
    Some(r)
}

fn default_url(source: &str, id: &str) -> String {
    match source {
        "alphaxiv" => format!("https://www.alphaxiv.org/abs/{id}"),
        "openalex" => format!("https://openalex.org/{id}"),
        "biorxiv" => format!("https://www.biorxiv.org/content/{id}"),
        "pubmed" => format!("https://pubmed.ncbi.nlm.nih.gov/{id}/"),
        _ => id.to_string(),
    }
}

fn parse_paper_text(r: &mut RemoteResult, text: &str) {
    let lines: Vec<&str> = text.lines().collect();
    let mut idx = 0usize;

    // alphaXiv reports start with a link line and contain no YAML/DOI header.
    if let Some(first) = lines.first() {
        if let Some(url) = first.trim().strip_prefix("alphaXiv:") {
            r.url = Some(url.trim().to_string());
            idx = 1;
        }
    }
    // Title: only look at the header region.  Publisher extracts put
    // boilerplate *before* the title ("arXiv preprint", journal headers,
    // GitHub links) and wrap long titles over several lines, while body
    // headings (figure captions) appear much later; searching the whole
    // document for `# ` used to title papers after a figure caption.
    let header_end = header_region_end(&lines, idx);
    let title_idx = find_title_line(&lines, idx, header_end);
    if let Some(line) = lines.get(title_idx) {
        let report_title = detailed_report_title(line);
        let mut title = report_title
            .unwrap_or_else(|| line.trim().trim_start_matches('#').trim())
            .to_string();
        let mut next = title_idx + 1;
        while report_title.is_none() && next < header_end {
            let candidate = lines[next].trim();
            if candidate.is_empty() {
                next += 1;
                continue;
            }
            if !title_continues(&title, candidate) {
                break;
            }
            title.push(' ');
            title.push_str(candidate);
            next += 1;
        }
        r.title = title.trim().to_string();
    }

    // Author block: lines between the title and the first affiliation/abstract.
    let mut author_fragments: Vec<&str> = Vec::new();
    let mut after_authors = title_idx + 1;
    for (i, line) in lines.iter().enumerate().skip(title_idx + 1) {
        let t = line.trim();
        if t.is_empty() {
            if author_fragments.is_empty() {
                continue;
            }
            after_authors = i + 1;
            break;
        }
        if t.starts_with('#') || t.starts_with("DOI:") || looks_like_date(t) {
            after_authors = i;
            break;
        }
        if looks_like_affiliation(t) {
            after_authors = i;
            break;
        }
        author_fragments.push(t);
        after_authors = i + 1;
    }
    if !author_fragments.is_empty() {
        let joined = author_fragments.join(" ");
        for fragment in joined.split([',', ';']) {
            if let Some(name) = clean_author_fragment(fragment) {
                if !r
                    .authors
                    .iter()
                    .any(|a| text::normalize(a) == text::normalize(&name))
                {
                    r.authors.push(name);
                }
            }
        }
    }

    // Date / DOI lines may appear before or after the author block.
    for line in &lines {
        let t = line.trim();
        if r.published.is_none() && looks_like_date(t) {
            r.published = Some(t.to_string());
            r.year = t.get(0..4).and_then(|y| y.parse().ok());
        }
        if let Some(doi) = t.strip_prefix("DOI:") {
            r.doi = Some(text::normalize_doi(doi.trim()));
        }
    }

    // Abstract: first substantial paragraph after the author/affiliation block.
    let mut abstract_lines = Vec::new();
    for line in lines.iter().skip(after_authors) {
        let t = line.trim();
        if t.is_empty() {
            if !abstract_lines.is_empty() {
                break;
            }
            continue;
        }
        let lower = t.to_lowercase();
        if lower.starts_with("i. introduction") || lower == "introduction" || t.starts_with("## ") {
            break;
        }
        if looks_like_affiliation(t) || t.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if t.chars().count() > 20 {
            abstract_lines.push(t);
        }
    }
    if !abstract_lines.is_empty() {
        r.abstract_text = Some(abstract_lines.join(" "));
    }

    if r.year.is_none() {
        r.year = arxiv_year(&r.id);
    }
    if r.arxiv_id.is_none() && is_arxiv_id(&r.id) {
        r.arxiv_id = Some(text::normalize_arxiv(&r.id));
    }
}

/// Stop scanning for the title once the body starts (or after a sane number
/// of header lines).
fn is_header_stop(line: &str) -> bool {
    let lower = line.to_lowercase();
    let lower = lower.trim();
    lower == "abstract"
        || lower.starts_with("abstract ")
        || lower == "introduction"
        || lower.starts_with("i. introduction")
        || lower.starts_with("1. introduction")
        || lower.starts_with("1 introduction")
        || lower.starts_with("keywords")
        || lower.starts_with("figure ")
        || lower.starts_with("figure.")
        || lower.starts_with("table ")
        || lower.starts_with("table.")
}

fn header_region_end(lines: &[&str], start: usize) -> usize {
    let mut nonempty = 0usize;
    for (i, line) in lines.iter().enumerate().skip(start) {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        nonempty += 1;
        if is_header_stop(t) || nonempty >= 40 {
            return i;
        }
    }
    lines.len()
}

/// Lines a publisher/arXiv extract inserts before the real title.
fn looks_like_header_boilerplate(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() {
        return true;
    }
    let lower = t.to_lowercase();
    if lower == "arxiv preprint"
        || lower == "preprint"
        || lower.starts_with("arxiv:")
        || lower.starts_with("alphaxiv:")
        || lower.starts_with("github:")
        || t.starts_with("http://")
        || t.starts_with("https://")
        || t.starts_with("DOI:")
        || looks_like_date(t)
        || t.chars().all(|c| c.is_ascii_digit())
    {
        return true;
    }
    lower.contains("computer graphics forum")
        || lower.contains("guest editor")
        || lower.contains("symposium on rendering")
        || (lower.starts_with("volume ") && lower.contains(", number "))
        || (lower.starts_with("published ") && lower.contains("20"))
}

fn plausible_title_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty()
        || looks_like_header_boilerplate(t)
        || looks_like_affiliation(t)
        || looks_like_date(t)
        || t.starts_with('#')
        || t.starts_with("```")
        || is_header_stop(t)
    {
        return false;
    }
    t.split_whitespace().count() >= 2 && t.chars().count() >= 8
}

// Some alphaXiv overview pages put a prose introduction before the actual title.
fn detailed_report_title(line: &str) -> Option<&str> {
    line.trim()
        .strip_prefix("## Detailed Report:")
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Pick the title start: a Markdown heading inside the header region wins,
/// otherwise the longest plausible header line (the real title is almost
/// always longer than venue/editor boilerplate and short author lines).
fn find_title_line(lines: &[&str], start: usize, end: usize) -> usize {
    if let Some(i) = (start..end).find(|&i| {
        lines[i].trim_start().starts_with("# ") || detailed_report_title(lines[i]).is_some()
    }) {
        return i;
    }
    let candidates = lines
        .iter()
        .take(end)
        .skip(start)
        .enumerate()
        .filter(|(_, line)| plausible_title_line(line.trim()))
        .map(|(offset, line)| (start + offset, line.trim().chars().count()));
    match candidates.max_by_key(|(_, len)| *len) {
        Some((i, _)) => i,
        None => start,
    }
}

/// Decide whether `next` continues a wrapped title line.
fn title_continues(title: &str, next: &str) -> bool {
    let next = next.trim();
    if next.chars().count() < 4
        || looks_like_header_boilerplate(next)
        || looks_like_affiliation(next)
        || looks_like_date(next)
        || next.starts_with('#')
        || is_header_stop(next)
    {
        return false;
    }
    // ALL-CAPS wrapped titles (common for graphics papers) carry on.
    let letters = next.chars().filter(|c| c.is_alphabetic()).count();
    let upper = next.chars().filter(|c| c.is_uppercase()).count();
    if letters >= 8 && upper * 10 >= letters * 9 {
        return true;
    }
    // Otherwise only when the previous line visibly dangles ("... for").
    let prev = title.trim_end().to_lowercase();
    if prev.ends_with('-') || prev.ends_with(',') {
        return true;
    }
    const CONNECTORS: &[&str] = &[
        "for", "of", "and", "the", "in", "on", "with", "via", "to", "from", "by", "using",
        "through", "across", "under", "over", "into", "a", "an", "or", "as", "at", "without",
        "toward", "towards", "between", "within", "beyond", "against",
    ];
    prev.split(|c: char| !c.is_alphanumeric())
        .rfind(|w| !w.is_empty())
        .is_some_and(|w| CONNECTORS.contains(&w))
}

fn looks_like_affiliation(line: &str) -> bool {
    let lower = line.to_lowercase();
    const MARKERS: &[&str] = &[
        "department",
        "university",
        "institute",
        "laboratory",
        "school",
        "college",
        "research",
        "academy",
        "faculty",
        "universit",
        "inria",
        "cnrs",
    ];
    MARKERS.iter().any(|m| lower.contains(m))
        || (line.chars().next().is_some_and(|c| c.is_ascii_digit())
            && line.chars().any(|c| c.is_ascii_uppercase()))
}

fn clean_author_fragment(fragment: &str) -> Option<String> {
    let cleaned: String = fragment
        .chars()
        .filter(|c| c.is_alphabetic() || c.is_whitespace() || matches!(c, '-' | '\'' | '.'))
        .collect();
    let cleaned = cleaned
        .split_whitespace()
        .filter(|t| !t.eq_ignore_ascii_case("and"))
        .collect::<Vec<_>>()
        .join(" ");
    let tokens: Vec<&str> = cleaned.split_whitespace().collect();
    if tokens.len() < 2 || tokens.len() > 5 {
        return None;
    }
    let lower = cleaned.to_lowercase();
    if looks_like_affiliation(&lower) {
        return None;
    }
    if !tokens
        .iter()
        .all(|t| t.chars().next().is_some_and(|c| c.is_uppercase()))
    {
        return None;
    }
    Some(cleaned)
}

fn arxiv_year(id: &str) -> Option<i64> {
    let (yymm, _) = id.split_once('.')?;
    if yymm.len() != 4 {
        return None;
    }
    let yy: i64 = yymm.get(0..2)?.parse().ok()?;
    Some(if yy < 90 { 2000 + yy } else { 1900 + yy })
}

fn looks_like_date(s: &str) -> bool {
    s.len() >= 10
        && s.as_bytes().get(4) == Some(&b'-')
        && s.as_bytes().get(7) == Some(&b'-')
        && s[0..4].chars().all(|c| c.is_ascii_digit())
}

fn parse_remote_ref(query: &str) -> Option<(Option<String>, String)> {
    let q = query.trim();
    if let Some(id) = cnki::journal_id(q) {
        return Some((Some("cnki".into()), id));
    }
    let (forced, mut id) = match q.split_once(':') {
        Some((prefix, rest)) if SOURCES.contains(&prefix) => (Some(prefix), rest.trim()),
        Some((prefix, rest)) if prefix.eq_ignore_ascii_case("arxiv") => {
            (Some("alphaxiv"), rest.trim())
        }
        Some((prefix, rest)) if prefix.eq_ignore_ascii_case("pmid") => {
            (Some("pubmed"), rest.trim())
        }
        Some((prefix, rest)) if prefix.eq_ignore_ascii_case("doi") => (None, rest.trim()),
        _ => (None, q),
    };
    if let Some(url) = id
        .strip_prefix("https://")
        .or_else(|| id.strip_prefix("http://"))
    {
        let url = url.split(['?', '#']).next()?.trim_end_matches('/');
        let (host, path) = url.split_once('/')?;
        id = match host.trim_start_matches("www.") {
            "doi.org" | "openalex.org" | "pubmed.ncbi.nlm.nih.gov" => path,
            "ncbi.nlm.nih.gov" => path.strip_prefix("pubmed/")?,
            "biorxiv.org" => native::versionless_id(
                path.strip_prefix("content/")?
                    .trim_end_matches(".pdf")
                    .trim_end_matches(".full"),
            ),
            "alphaxiv.org" | "arxiv.org" => path.split_once('/')?.1.trim_end_matches(".pdf"),
            _ => return None,
        };
    }
    if id.chars().any(|c| c.is_whitespace() || c.is_control())
        || id.split('/').any(|s| matches!(s, "" | "." | ".."))
    {
        return None;
    }
    if let Some(source) = forced {
        return Some((Some(source.into()), id.to_owned()));
    }
    if id.starts_with("10.") && id.contains('/') {
        return Some((None, id.to_owned()));
    }
    if is_arxiv_id(id) {
        return Some((Some("alphaxiv".into()), id.to_owned()));
    }
    if id.len() > 1 && id.starts_with(['W', 'w']) && id[1..].bytes().all(|c| c.is_ascii_digit()) {
        return Some((Some("openalex".into()), id.to_ascii_uppercase()));
    }
    if id.len() <= 9 && id.bytes().all(|b| b.is_ascii_digit()) {
        return Some((Some("pubmed".into()), id.to_owned()));
    }
    None
}

fn is_arxiv_id(q: &str) -> bool {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?:[0-9]{4}\.[0-9]{4,5}|[a-zA-Z][a-zA-Z.-]*/[0-9]{7})(v[0-9]+)?$")
            .expect("arxiv regex")
    })
    .is_match(q)
}

fn detect_source(id: &str) -> String {
    if id.starts_with("10.1101/") {
        "biorxiv".to_string()
    } else if id.starts_with('W') && id[1..].chars().all(|c| c.is_ascii_digit()) {
        "openalex".to_string()
    } else if is_arxiv_id(id) {
        "alphaxiv".to_string()
    } else if id.chars().all(|c| c.is_ascii_digit()) {
        "pubmed".to_string()
    } else {
        "openalex".to_string()
    }
}

fn safe_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn report_path(cfg: &Config, source: &str, id: &str) -> PathBuf {
    cfg.data_dir
        .join("remote")
        .join(source)
        .join(format!("{}.md", safe_id(id)))
}

fn render_body(r: &RemoteResult) -> String {
    let mut out = String::new();
    if let Some(report) = &r.report {
        out.push_str(report.trim());
        out.push('\n');
    } else {
        if let Some(abstract_text) = &r.abstract_text {
            out.push_str(abstract_text.trim());
            out.push_str("\n\n");
        }
        for snippet in &r.snippets {
            out.push_str(snippet.trim());
            out.push_str("\n\n");
        }
    }
    out
}

fn render_report(r: &RemoteResult) -> String {
    let mut out = String::new();
    out.push_str("---\n");
    out.push_str(&format!("source: {}\n", r.source));
    out.push_str(&format!("id: {}\n", r.id));
    out.push_str(&format!("title: {}\n", r.title));
    if !r.authors.is_empty() {
        out.push_str(&format!("authors: {}\n", r.authors.join("; ")));
    }
    if let Some(published) = &r.published {
        out.push_str(&format!("date: {published}\n"));
    }
    if let Some(doi) = &r.doi {
        out.push_str(&format!("doi: {doi}\n"));
    }
    if let Some(arxiv) = &r.arxiv_id {
        out.push_str(&format!("arxiv: {arxiv}\n"));
    }
    for (name, value) in [
        ("url", &r.url),
        ("venue", &r.venue),
        ("volume", &r.citation.volume),
        ("issue", &r.citation.issue),
        ("pages", &r.citation.pages),
    ] {
        if let Some(value) = value {
            out.push_str(&format!("{name}: {value}\n"));
        }
    }
    if !r.citation.keywords.is_empty() {
        out.push_str(&format!("keywords: {}\n", r.citation.keywords.join("; ")));
    }
    out.push_str(&format!("origin: {}\n", r.provenance));
    out.push_str("---\n\n");
    out.push_str(&render_body(r));
    out
}

fn remote_surname(name: &str) -> Option<String> {
    let token = name
        .split_whitespace()
        .rfind(|t| t.chars().any(|c| c.is_alphabetic()))?;
    let folded = text::ascii_fold(token).to_lowercase();
    let clean: String = folded
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    (!clean.is_empty()).then_some(clean)
}

fn make_work_id(conn: &rusqlite::Connection, r: &RemoteResult) -> Result<String> {
    let author = r.authors.first().and_then(|a| remote_surname(a));
    let acr = text::acronym(&r.title, 3);
    let base = match (author, r.year) {
        (Some(a), Some(y)) => format!("{a}{y}{acr}"),
        _ => format!("remote-{}-{}", r.source, text::slugify(&r.id)),
    };
    let mut id = base.clone();
    let mut n = 2;
    loop {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM works WHERE work_id=?1)",
            params![id],
            |x| x.get(0),
        )?;
        if !exists {
            return Ok(id);
        }
        id = format!("{base}-{n}");
        n += 1;
    }
}

fn check_identifiers(conn: &rusqlite::Connection, result: &RemoteResult) -> Result<()> {
    if let Some(doi) = result.doi.as_deref().map(text::normalize_doi) {
        let owner: Option<String> = conn
            .query_row(
                "SELECT work_id FROM works WHERE doi_norm=?1",
                params![doi],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(owner) = owner {
            return Err(fail(
                1,
                format!("DOI {doi} already belongs to local work {owner}; no promote needed"),
            ));
        }
    }
    if let Some(arxiv) = result.arxiv_id.as_deref().map(text::normalize_arxiv) {
        let owner: Option<String> = conn
            .query_row(
                "SELECT work_id FROM works WHERE arxiv_norm=?1
                 OR arxiv_norm GLOB ?1 || 'v[0-9]*' LIMIT 1",
                params![native::versionless_id(&arxiv)],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(owner) = owner {
            return Err(fail(
                1,
                format!("arXiv {arxiv} already belongs to local work {owner}; no promote needed"),
            ));
        }
    }
    Ok(())
}

const HTTP_USER_AGENT: &str = concat!(
    "paperlit/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/dudujerry452/paperlit)"
);

fn curl_program() -> String {
    std::env::var("PAPERLIT_CURL").unwrap_or_else(|_| "curl".to_string())
}

fn is_pdf(path: &Path) -> bool {
    fs::read(path)
        .map(|bytes| bytes.starts_with(b"%PDF") && bytes.len() > 1000)
        .unwrap_or(false)
}

/// Where a partial PDF download lives between attempts.  arXiv throttles
/// large PDFs, so a failed transfer must survive and resume (`curl -C -`)
/// instead of restarting from byte 0.
fn partial_path(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    target.with_file_name(name)
}

fn download_file(url: &str, target: &Path) -> Result<()> {
    if is_pdf(target) {
        return Ok(());
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let part = partial_path(target);
    let program = curl_program();
    // No short hard cap: a 20 MB arXiv PDF at a throttled rate easily needs
    // more than 180 s.  Stall detection (`--speed-limit`/`--speed-time`)
    // aborts genuinely dead transfers much sooner.
    let max_time = std::env::var("PAPERLIT_CURL_MAX_TIME").unwrap_or_else(|_| "3600".to_string());
    let mut resume = part.metadata().map(|m| m.len()).unwrap_or(0) > 0;
    let mut last_error = String::new();

    for _attempt in 1..=2u32 {
        let mut cmd = Command::new(&program);
        cmd.args([
            "--disable",
            "--globoff",
            "--proto",
            "=https,http",
            "--proto-redir",
            "=https,http",
            "--fail",
            "--location",
            "--silent",
            "--show-error",
            "--retry",
            "3",
            "--retry-delay",
            "5",
            "--retry-connrefused",
            "--max-time",
            &max_time,
            "--speed-limit",
            "1024",
            "--speed-time",
            "120",
            "--user-agent",
            HTTP_USER_AGENT,
        ]);
        if resume {
            cmd.args(["-C", "-"]);
        }
        let output = cmd
            .arg("--output")
            .arg(&part)
            .arg("--url")
            .arg(url)
            .output()
            .map_err(|e| fail(5, format!("failed to run {program}: {e}")))?;
        if output.status.success() {
            if !is_pdf(&part) {
                let _ = fs::remove_file(&part);
                return Err(fail(
                    5,
                    format!("{url} did not return a PDF (server may require login)"),
                ));
            }
            fs::rename(&part, target)?;
            return Ok(());
        }
        let code = output.status.code();
        last_error = String::from_utf8_lossy(&output.stderr).trim().to_string();
        // curl exit 33: the server does not support byte ranges.  Drop the
        // partial and start over once.
        if resume && code == Some(33) {
            let _ = fs::remove_file(&part);
            resume = false;
            continue;
        }
        break;
    }
    Err(fail(
        5,
        format!(
            "{program} failed for {url}: {last_error} (partial kept at {})",
            part.display()
        ),
    ))
}

fn json_pdf_url(value: &Value) -> Option<String> {
    let candidates = [value.get("best_oa_location"), value.get("primary_location")];
    for location in candidates.into_iter().flatten() {
        if let Some(url) = location.get("pdf_url").and_then(|v| v.as_str()) {
            return Some(url.to_string());
        }
    }
    if let Some(locations) = value.get("locations").and_then(|v| v.as_array()) {
        for location in locations {
            if let Some(url) = location.get("pdf_url").and_then(|v| v.as_str()) {
                return Some(url.to_string());
            }
        }
    }
    if let Some(url) = value
        .get("open_access")
        .and_then(|v| v.get("oa_url"))
        .and_then(|v| v.as_str())
    {
        if url.to_ascii_lowercase().contains(".pdf") {
            return Some(url.to_string());
        }
    }
    None
}

fn resolve_pdf_urls(source: &str, id: &str, result: &RemoteResult) -> Result<Vec<String>> {
    let mut urls = Vec::new();
    if source == "alphaxiv" {
        if is_arxiv_id(id) {
            urls.push(format!("https://arxiv.org/pdf/{id}.pdf"));
        } else {
            urls.push(format!(
                "https://www.alphaxiv.org/abs/{}.pdf",
                urlencoding::encode(id)
            ));
        }
    }
    // PLOS ONE exposes a stable printable-PDF endpoint.  OpenAlex often points
    // at a PMC landing page that blocks automated PDF fetches.
    if let Some(doi) = result.doi.as_deref() {
        if doi.starts_with("10.1371/journal.pone.") {
            urls.push(format!(
                "https://journals.plos.org/plosone/article/file?id={doi}&type=printable"
            ));
        }
    }
    if let Some(url) = &result.url {
        if url.to_ascii_lowercase().contains(".pdf") {
            urls.push(url.clone());
        }
    }
    if let Some(pdf) = &result.pdf_url {
        urls.push(pdf.clone());
    }
    // A PubMed article may only carry a DOI. OpenAlex details already include
    // the OA locations; never repeat that lookup for an OpenAlex result.
    if source == "pubmed" && urls.is_empty() {
        if let Some(doi) = &result.doi {
            if let Some(pdf) = native::openalex_paper(doi)?.pdf_url {
                urls.push(pdf);
            }
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    urls.retain(|url| seen.insert(url.clone()));
    Ok(urls)
}

pub(super) fn pdf_target(cfg: &Config, source: &str, id: &str) -> PathBuf {
    cfg.data_dir
        .join("remote")
        .join(source)
        .join(format!("{}.pdf", safe_id(id)))
}

/// Same as `fetch_pdf` but writes to an explicit target path, so `grab` can
/// reuse the whole resolution/download chain without touching the data dir.
pub(super) fn fetch_pdf_to_with(
    source: &str,
    id: &str,
    result: &RemoteResult,
    target: &Path,
) -> Result<Option<PathBuf>> {
    if is_pdf(target) {
        return Ok(Some(target.to_path_buf()));
    }
    let urls = resolve_pdf_urls(source, id, result)?;
    if urls.is_empty() && source != "cnki" {
        return Ok(None);
    }
    let mut last_error = None;
    for (i, url) in urls.iter().enumerate() {
        // A partial from a different URL is not the same file: restart.
        if i > 0 {
            let _ = fs::remove_file(partial_path(target));
        }
        match download_file(url, target) {
            Ok(()) => return Ok(Some(target.to_path_buf())),
            Err(err) => last_error = Some(err),
        }
    }
    if source == "cnki" {
        cnki::download(result, target)?;
        return Ok(Some(target.to_path_buf()));
    }
    let err = last_error.unwrap_or_else(|| fail(5, "no PDF URL succeeded"));
    let message = format!("{err:#}");
    let reason = if message.contains("403")
        || message.contains("429")
        || message.to_ascii_lowercase().contains("challenge")
    {
        "challenge"
    } else if message.contains("401") || message.to_ascii_lowercase().contains("login") {
        "login"
    } else if message.contains("not a PDF") || message.contains("did not return a PDF") {
        "non-pdf"
    } else {
        "network"
    };
    Err(crate::error::fail_pdf(reason, message))
}

pub(super) fn scripts_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("PAPERLIT_SCRIPTS_DIR") {
        return Some(PathBuf::from(dir));
    }
    let exe = std::env::current_exe().ok()?;
    let prefix = exe.parent()?.parent()?;
    let bundled = prefix.join("share/paperlit/scripts");
    if bundled.is_dir() {
        return Some(bundled);
    }
    let target = prefix
        .ancestors()
        .take(3)
        .find(|dir| dir.ends_with("target"))?;
    let scripts = target.parent()?.join("scripts");
    scripts.is_dir().then_some(scripts)
}

/// Promoted OpenAlex/PubMed entries often contain only metadata + abstract.
/// A full paper (alphaXiv extraction or PDF-converted text) has an
/// Introduction/References section and is much longer.
fn report_is_abstract_only(text: &str) -> bool {
    let chars = text.chars().filter(|c| !c.is_whitespace()).count();
    if chars < 2500 {
        return true;
    }
    let lower = text.to_lowercase();
    let has_body = [
        "\nintroduction",
        "\ni. introduction",
        "\n1 introduction",
        "\n1. introduction",
        "\n2 introduction",
        "\nreferences",
        "\n# references",
        "\n## 1 ",
    ]
    .iter()
    .any(|marker| lower.contains(marker));
    !has_body && chars < 12000
}

fn convert_for_work(cfg: &Config, work_id: &str, pdf: &Path) -> Result<ConvertedText> {
    let opts = ConvertOptions {
        write_md: false,
        data_dir: cfg.data_dir.clone(),
        corpus_root: cfg.corpus_root.clone(),
    };
    let target = convert::target_path(&opts, work_id, pdf);
    if target.exists() {
        let text = fs::read_to_string(&target)?;
        let pages = convert::count_pages(&text);
        let (text_status, text_quality) = convert::assess_quality(&text, pages);
        let (sha256, bytes) = sha256_file(&target)?;
        return Ok(ConvertedText {
            path: target,
            sha256,
            bytes,
            pages,
            text_status,
            text_quality,
        });
    }
    convert::convert_pdf(pdf, &target)
}

struct FileInsert<'a> {
    role: &'a str,
    text_status: &'a str,
    text_quality: Option<&'a str>,
    pages: Option<i64>,
}

fn insert_file(
    tx: &rusqlite::Transaction<'_>,
    work_id: &str,
    path: &Path,
    ts: i64,
    meta: FileInsert<'_>,
) -> Result<()> {
    let (sha256, bytes) = sha256_file(path)?;
    tx.execute(
        "INSERT INTO files(
            file_id, work_id, role, path, sha256, bytes, text_status,
            pages, text_quality, version, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10)
         ON CONFLICT(path) DO UPDATE SET
            work_id=excluded.work_id, role=excluded.role, sha256=excluded.sha256,
            bytes=excluded.bytes, text_status=excluded.text_status,
            pages=excluded.pages, text_quality=excluded.text_quality,
            version=files.version+1, added_at=excluded.added_at",
        params![
            file_id_for_path(path),
            work_id,
            meta.role,
            path.to_string_lossy(),
            sha256,
            bytes,
            meta.text_status,
            meta.pages,
            meta.text_quality,
            ts
        ],
    )?;
    Ok(())
}

fn ensure_promoted_assets(
    cfg: &Config,
    conn: &mut rusqlite::Connection,
    work_id: &str,
    source: &str,
    id: &str,
    warn: &mut impl FnMut(String),
) -> Result<()> {
    let Some(work) = load_work(conn, work_id)? else {
        return Ok(());
    };
    let has_pdf = work.files.iter().any(|f| f.role == "pdf");
    if has_pdf {
        pdf::clear_pdf_failure(conn, work_id)?;
    }
    let has_md = work.files.iter().any(|f| f.role == "md");
    let remote_text = work
        .files
        .iter()
        .find(|f| f.role == "remote-report")
        .and_then(|f| fs::read_to_string(&f.path).ok());
    let abstract_only = remote_text
        .as_deref()
        .map(report_is_abstract_only)
        .unwrap_or(false);

    let pdf = if has_pdf {
        work.files
            .iter()
            .find(|f| f.role == "pdf")
            .map(|f| f.path.clone())
    } else {
        // Old reports do not store OA locations or the latest bioRxiv version.
        let result = if matches!(source, "openalex" | "biorxiv" | "cnki") {
            fetch_paper(source, id)?
        } else {
            let mut result = RemoteResult::new(source, id);
            result.arxiv_id = work.arxiv_id.clone();
            result.doi = work.doi.clone();
            result
        };
        match pdf::fetch_pdf_hybrid(source, id, &result, &pdf_target(cfg, source, id), true) {
            Ok(path) => Some(path),
            Err(err) => {
                warn(format!("PDF download skipped: {err}"));
                if let Err(record_err) = pdf::store_failure(conn, work_id, &err) {
                    warn(format!("could not record PDF failure: {record_err}"));
                }
                None
            }
        }
    };
    if pdf.is_none() && !has_pdf {
        return Ok(());
    }
    let converted = if abstract_only && !has_md {
        pdf.as_deref()
            .and_then(|pdf| match convert_for_work(cfg, work_id, pdf) {
                Ok(text) => Some(text),
                Err(err) => {
                    warn(format!("PDF conversion skipped: {err}"));
                    None
                }
            })
    } else {
        None
    };
    if has_pdf && converted.is_none() {
        return Ok(());
    }

    let ts = now();
    let tx = conn.transaction()?;
    if !has_pdf {
        if let Some(pdf) = &pdf {
            insert_file(
                &tx,
                work_id,
                pdf,
                ts,
                FileInsert {
                    role: "pdf",
                    text_status: "available",
                    text_quality: None,
                    pages: None,
                },
            )?;
        }
    }
    if let Some(text) = &converted {
        insert_file(
            &tx,
            work_id,
            &text.path,
            ts,
            FileInsert {
                role: "md",
                text_status: &text.text_status,
                text_quality: text.text_quality.as_deref(),
                pages: text.pages,
            },
        )?;
    }
    pdf::clear_pdf_failure(&tx, work_id)?;
    record_event(
        &tx,
        "promote-assets",
        Some(work_id),
        &serde_json::json!({
            "pdf": pdf.as_ref().map(|p| p.to_string_lossy().to_string()),
            "converted": converted.as_ref().map(|c| c.path.to_string_lossy().to_string()),
        }),
    )?;
    tx.commit()?;
    Ok(())
}

pub fn promote(cfg: &Config, remote_id: &str, curate: bool) -> Result<Work> {
    promote_with_warnings(cfg, remote_id, curate, |msg| eprintln!("warning: {msg}"))
}

pub(crate) fn promote_with_warnings(
    cfg: &Config,
    remote_id: &str,
    curate: bool,
    mut warn: impl FnMut(String),
) -> Result<Work> {
    let (source, id) = match parse_remote_ref(remote_id) {
        Some((Some(source), id)) => (source, id),
        Some((None, id)) => (detect_source(&id), id),
        None => {
            return Err(fail(
                2,
                format!(
                    "not a remote id: {remote_id:?} (use source:id, DOI, arXiv id, W…, or PMID)"
                ),
            ))
        }
    };
    let Some(mut conn) = db::open_optional_rw_migrated(&cfg.db_path())? else {
        return Err(unavailable("catalog not initialized; run `paperlit init`"));
    };
    let origin = format!("remote:{source}:{id}");

    // Idempotent: an already promoted work does not need another network call.
    let existing: Option<(String, String, Option<String>)> = conn
        .query_row(
            "SELECT work_id, status, origin FROM works WHERE origin=?1",
            params![origin],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((work_id, status, _)) = existing {
        if status == "archived" {
            return Err(fail(1, format!("work {work_id} is archived")));
        }
        // An older promotion may have only the remote report.  Fill in the
        // PDF, and convert it when the remote text is abstract-only.
        if let Err(err) = ensure_promoted_assets(cfg, &mut conn, &work_id, &source, &id, &mut warn)
        {
            warn(format!("could not complete promoted assets: {err}"));
        }
        if curate && status != "curated" {
            return curate_impl(&mut conn, &work_id, true);
        }
        return load_work(&conn, &work_id)?
            .ok_or_else(|| not_found(format!("work {work_id} disappeared")));
    }

    let mut result = fetch_paper(&source, &id)?;
    check_identifiers(&conn, &result)?;
    let work_id = make_work_id(&conn, &result)?;
    let abstract_only = report_is_abstract_only(result.report.as_deref().unwrap_or(""));
    let mut pdf_failure = None;
    let pdf =
        match pdf::fetch_pdf_hybrid(&source, &id, &result, &pdf_target(cfg, &source, &id), true) {
            Ok(path) => Some(path),
            Err(err) => {
                warn(format!("PDF download skipped: {err}"));
                pdf_failure = Some(err);
                None
            }
        };
    cnki::supplement(&mut result, pdf.as_deref());
    let content = render_report(&result);
    let path = report_path(cfg, &source, &id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if !path.exists() {
        write_atomic(&path, content.as_bytes())?;
    }
    let converted = if abstract_only {
        pdf.as_deref()
            .and_then(|pdf| match convert_for_work(cfg, &work_id, pdf) {
                Ok(text) => Some(text),
                Err(err) => {
                    warn(format!("PDF conversion skipped: {err}"));
                    None
                }
            })
    } else {
        None
    };
    let ts = now();
    let status = if curate { "curated" } else { "remote-cache" };
    let curated_at = if curate { Some(ts) } else { None };
    let doi_norm = result.doi.as_deref().map(text::normalize_doi);
    let arxiv_norm = result.arxiv_id.as_deref().map(text::normalize_arxiv);

    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO works(
            work_id, kind, title, title_norm, year, doi, doi_norm, arxiv_id, arxiv_norm,
            status, origin, created_at, updated_at, curated_at,
            source, source_id, source_url, venue, abstract, volume, issue, pages, keywords)
         VALUES (?1, 'paper', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?12,
                 ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
        params![
            work_id,
            result.title,
            text::normalize(&result.title),
            result.year,
            result.doi,
            doi_norm,
            result.arxiv_id,
            arxiv_norm,
            status,
            origin,
            ts,
            curated_at,
            source,
            id,
            result.url,
            result.venue,
            result.abstract_text,
            result.citation.volume,
            result.citation.issue,
            result.citation.pages,
            serde_json::to_string(&result.citation.keywords)?,
        ],
    )?;
    for (i, author) in result.authors.iter().enumerate() {
        tx.execute(
            "INSERT INTO authors(work_id, position, name, name_norm) VALUES (?1, ?2, ?3, ?4)",
            params![work_id, i as i64, author, text::normalize(author)],
        )?;
    }
    let mut aliases: Vec<(String, &str)> = vec![
        (work_id.clone(), "work_id"),
        (result.title.clone(), "title"),
        (id.clone(), "remote-id"),
        (origin.clone(), "origin"),
    ];
    if let Some(doi) = &result.doi {
        aliases.push((doi.clone(), "doi"));
    }
    if let Some(arxiv) = &result.arxiv_id {
        aliases.push((arxiv.clone(), "arxiv"));
    }
    for (alias, kind) in aliases {
        let norm = text::normalize(&alias);
        if norm.is_empty() {
            continue;
        }
        tx.execute(
            "INSERT OR IGNORE INTO aliases(work_id, alias, alias_norm, kind)
             VALUES (?1, ?2, ?3, ?4)",
            params![work_id, alias, norm, kind],
        )?;
    }
    insert_file(
        &tx,
        &work_id,
        &path,
        ts,
        FileInsert {
            role: "remote-report",
            text_status: "available",
            text_quality: abstract_only.then_some("abstract-only"),
            pages: None,
        },
    )?;
    if let Some(pdf) = &pdf {
        insert_file(
            &tx,
            &work_id,
            pdf,
            ts,
            FileInsert {
                role: "pdf",
                text_status: "available",
                text_quality: None,
                pages: None,
            },
        )?;
    }
    if let Some(text) = &converted {
        insert_file(
            &tx,
            &work_id,
            &text.path,
            ts,
            FileInsert {
                role: "md",
                text_status: &text.text_status,
                text_quality: text.text_quality.as_deref(),
                pages: text.pages,
            },
        )?;
    }
    if pdf.is_some() {
        pdf::clear_pdf_failure(&tx, &work_id)?;
    }
    record_event(
        &tx,
        "promote",
        Some(&work_id),
        &serde_json::json!({
            "source": source,
            "id": id,
            "origin": origin,
            "curated": curate,
            "path": path,
            "pdf": pdf.as_ref().map(|p| p.to_string_lossy().to_string()),
            "converted": converted.as_ref().map(|c| c.path.to_string_lossy().to_string()),
            "abstract_only": abstract_only,
        }),
    )?;
    tx.commit()?;
    if let Some(err) = pdf_failure {
        pdf::record_pdf_failure(cfg, &work_id, &err);
    }
    db::rebuild_fts(&conn)?;
    load_work(&conn, &work_id)?.ok_or_else(|| not_found(format!("work {work_id} disappeared")))
}

// ---------------------------------------------------------------- grab ----

/// One grabbed paper: files live under `<dest>/<source>/<id>/` and nothing is
/// written to the catalog.
#[derive(Debug, Clone, Serialize)]
pub struct GrabResult {
    pub source: String,
    pub url: Option<String>,
    pub authors: Vec<String>,
    pub venue: Option<String>,
    #[serde(flatten)]
    pub citation: Citation,
    pub id: String,
    pub title: String,
    pub year: Option<i64>,
    pub doi: Option<String>,
    pub arxiv_id: Option<String>,
    pub origin: String,
    pub label: String,
    pub dir: PathBuf,
    pub pdf: Option<PathBuf>,
    pub md: Option<PathBuf>,
    pub report: PathBuf,
    pub text_quality: Option<String>,
    pub abstract_only: bool,
}

fn assess_md(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let pages = convert::count_pages(&text);
    let (_, quality) = convert::assess_quality(&text, pages);
    quality
}

/// When there is no usable PDF, keep a Markdown copy of the remote full text.
/// Abstract-only reports are not pretending to be full text: `report.md`
/// already holds the abstract and `md` stays `None`.
fn fallback_md(
    result: &RemoteResult,
    abstract_only: bool,
    target: &Path,
) -> Result<Option<PathBuf>> {
    if target.exists() {
        return Ok(Some(target.to_path_buf()));
    }
    if abstract_only {
        return Ok(None);
    }
    write_atomic(target, render_body(result).as_bytes())?;
    Ok(Some(target.to_path_buf()))
}

/// Fetch a remote paper's assets (PDF + Markdown + report) into a plain
/// directory.  Reuses the promote pipeline, including its fallbacks, but never
/// touches the catalog: no `work_id`, no `files`/`events`, no FTS rebuild, and
/// no `init` requirement.
pub fn grab(remote_id: &str, dest: Option<&Path>) -> Result<GrabResult> {
    grab_with_warnings(remote_id, dest, |warning| eprintln!("warning: {warning}"))
}

pub(crate) fn grab_with_warnings(
    remote_id: &str,
    dest: Option<&Path>,
    mut warn: impl FnMut(String),
) -> Result<GrabResult> {
    let (source, id) = match parse_remote_ref(remote_id) {
        Some((Some(source), id)) => (source, id),
        Some((None, id)) => (detect_source(&id), id),
        None => {
            return Err(fail(
                2,
                format!(
                    "not a remote id: {remote_id:?} (use source:id, DOI, arXiv id, W…, or PMID)"
                ),
            ))
        }
    };
    let dest = match dest {
        Some(path) => path.to_path_buf(),
        None => crate::config::grab_dir()?,
    };
    let dir = dest.join(&source).join(safe_id(&id));
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;

    let mut result = fetch_paper(&source, &id)?;
    let abstract_only = report_is_abstract_only(result.report.as_deref().unwrap_or(""));

    let pdf_path = dir.join("paper.pdf");
    let pdf = match pdf::fetch_pdf_hybrid(&source, &id, &result, &pdf_path, true) {
        Ok(path) => Some(path),
        Err(err) => {
            warn(format!("PDF download skipped: {err}"));
            None
        }
    };

    cnki::supplement(&mut result, pdf.as_deref());
    let report = dir.join("report.md");
    if !report.exists() {
        write_atomic(&report, render_report(&result).as_bytes())?;
    }

    let md_path = dir.join("paper.md");
    let md = if md_path.exists() {
        Some(md_path)
    } else if let Some(pdf) = &pdf {
        match convert::convert_pdf(pdf, &md_path) {
            Ok(text) => Some(text.path),
            Err(err) => {
                warn(format!("PDF conversion skipped: {err}"));
                fallback_md(&result, abstract_only, &md_path)?
            }
        }
    } else {
        if abstract_only {
            warn("no full text available; report.md holds the abstract only".into());
        }
        fallback_md(&result, abstract_only, &md_path)?
    };
    // The remote report can be abstract-only even after a successful PDF grab.
    let abstract_only = abstract_only && md.is_none() && pdf.is_none();
    let text_quality = match &md {
        Some(path) => assess_md(path),
        None if abstract_only => Some("abstract-only".to_string()),
        None => None,
    };

    Ok(GrabResult {
        label: result.label.clone(),
        origin: result.provenance.clone(),
        source,
        id,
        title: result.title,
        url: result.url,
        authors: result.authors,
        venue: result.venue,
        citation: result.citation,
        year: result.year,
        doi: result.doi,
        arxiv_id: result.arxiv_id,
        dir,
        pdf,
        md,
        report,
        text_quality,
        abstract_only,
    })
}

/// Rebuild the official Markdown-pull attachment (remote report) for an
/// existing work.  This only refreshes `remote-report`; PDF and generated
/// Markdown versions, groups, stars and remarks stay untouched.
pub fn refetch_markdown_pull(cfg: &Config, work_id: &str) -> Result<Work> {
    let Some(mut conn) = db::open_optional_rw_migrated(&cfg.db_path())? else {
        return Err(unavailable("catalog not initialized; run `paperlit init`"));
    };
    let work =
        load_work(&conn, work_id)?.ok_or_else(|| not_found(format!("work {work_id} not found")))?;
    if work.status == "archived" {
        return Err(fail(1, format!("work {work_id} is archived")));
    }
    if work.status != "curated" && work.status != "remote-cache" {
        return Err(fail(1, "仅支持本地文献和已缓存文献"));
    }
    let source = if work.source == "local" {
        work.origin
            .strip_prefix("remote:")
            .and_then(|s| s.split(':').next())
            .unwrap_or("local")
            .to_string()
    } else {
        work.source.clone()
    };
    let remote_id = work
        .source_id
        .clone()
        .or_else(|| {
            work.origin
                .strip_prefix("remote:")
                .and_then(|s| s.split_once(':'))
                .map(|(_, id)| id.to_owned())
        })
        .ok_or_else(|| fail(2, "该文献没有远端来源，无法重新拉取 Markdown"))?;
    if source == "local" {
        return Err(fail(2, "该文献没有远端来源，无法重新拉取 Markdown"));
    }
    let result = fetch_paper(&source, &remote_id)?;
    let abstract_only = report_is_abstract_only(result.report.as_deref().unwrap_or(""));
    let content = render_report(&result);
    let path = report_path(cfg, &source, &remote_id);
    let dir = path.parent().context("缺少报告目录")?;
    fs::create_dir_all(dir)?;
    let ts = now();
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    // The canonical filename can outlive its catalog row. Never take over a
    // different attachment, even if two remote IDs map to the same safe_id.
    let conflict: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM files WHERE
            (path=?1 AND (work_id<>?2 OR role<>'remote-report')) OR
            (work_id=?2 AND role='remote-report' AND path<>?1))",
        params![path.to_string_lossy(), work_id],
        |row| row.get(0),
    )?;
    anyhow::ensure!(!conflict && !path.is_symlink(), "远端报告路径冲突，未替换");
    // Keep the stable path used by Markdown undo, but retain different bytes
    // in a separate file. Do not add a second live report or a generated MD.
    let mut backup = None;
    if path.try_exists()? {
        if fs::read(&path)? != content.as_bytes() {
            use std::io::Write;
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            tmp.write_all(content.as_bytes())?;
            tmp.as_file().sync_all()?;
            let archive = tempfile::Builder::new()
                .prefix("previous-")
                .tempdir_in(dir)?;
            let old = archive
                .path()
                .join(path.file_name().context("缺少报告文件名")?);
            fs::hard_link(&path, &old)?;
            let _ = archive.keep();
            backup = Some(old);
            tmp.persist(&path)?;
        }
    } else {
        write_atomic(&path, content.as_bytes())?;
    }
    let (hash, _) = sha256_file(&path)?;
    tx.execute(
        "DELETE FROM chunks WHERE file_id IN (SELECT file_id FROM files WHERE path=?1 AND sha256<>?2)",
        params![path.to_string_lossy(), hash],
    )?;
    insert_file(
        &tx,
        work_id,
        &path,
        ts,
        FileInsert {
            role: "remote-report",
            text_status: "available",
            text_quality: abstract_only.then_some("abstract-only"),
            pages: None,
        },
    )?;
    record_event(
        &tx,
        "fetch-md-pull",
        Some(work_id),
        &serde_json::json!({
            "source": source,
            "id": remote_id,
            "path": path,
            "previous": backup,
        }),
    )?;
    tx.commit()?;
    load_work(&conn, work_id)?.ok_or_else(|| not_found(format!("work {work_id} disappeared")))
}

pub fn curate(cfg: &Config, work_id: &str) -> Result<Work> {
    let Some(mut conn) = open_optional_rw(&cfg.db_path())? else {
        return Err(unavailable("catalog not initialized; run `paperlit init`"));
    };
    curate_impl(&mut conn, work_id, false)
}

fn curate_impl(conn: &mut rusqlite::Connection, work_id: &str, from_promote: bool) -> Result<Work> {
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM works WHERE work_id=?1",
            params![work_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(status) = status else {
        return Err(not_found(format!("work {work_id} not found")));
    };
    if status == "archived" {
        return Err(fail(1, format!("work {work_id} is archived")));
    }
    if status != "curated" {
        let ts = now();
        conn.execute(
            "UPDATE works SET status='curated', curated_at=?2, updated_at=?2 WHERE work_id=?1",
            params![work_id, ts],
        )?;
        record_event(
            conn,
            "curate",
            Some(work_id),
            &serde_json::json!({ "from": status, "from_promote": from_promote }),
        )?;
        db::rebuild_fts(conn)?;
    }
    load_work(conn, work_id)?.ok_or_else(|| not_found(format!("work {work_id} disappeared")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed_title(id: &str, text: &str) -> String {
        let mut r = RemoteResult::new("alphaxiv", id);
        parse_paper_text(&mut r, text);
        r.title
    }

    #[test]
    fn title_from_alphaxiv_detailed_report_not_prose() {
        let text = "alphaXiv: https://www.alphaxiv.org/abs/1812.08434\n\n\
This report provides a detailed analysis of a paper and begins with a long introduction.\n\n\
---\n\n## Detailed Report: Graph Neural Networks: A Review of Methods and Applications\n\n\
### 1. Authors\n\nA long paragraph that must not be used as the title of the paper.\n";
        assert_eq!(
            parsed_title("1812.08434", text),
            "Graph Neural Networks: A Review of Methods and Applications"
        );
    }

    #[test]
    fn title_skips_publisher_boilerplate() {
        // Real alphaXiv extracts: "arXiv preprint" precedes the title, and the
        // title wraps over two ALL-CAPS lines.
        let text = "alphaXiv: https://www.alphaxiv.org/abs/2612.03104\n\n\
arXiv preprint\n\
VFOM-GS: VOLUMETRIC FOURIER OPACITY MAPS FOR\n\
RELIGHTABLE GAUSSIAN SMOKE RECONSTRUCTION\n\
Youchen Xie\n1\n, Yuefan Shen\n2\n, Kui Wu\n2\n1\nNanjing University\n";
        assert_eq!(
            parsed_title("2612.03104", text),
            "VFOM-GS: VOLUMETRIC FOURIER OPACITY MAPS FOR RELIGHTABLE GAUSSIAN SMOKE RECONSTRUCTION"
        );
    }

    #[test]
    fn title_skips_journal_header_and_github_link() {
        let text = "alphaXiv: https://www.alphaxiv.org/abs/2607.13695\n\n\
Eurographics Symposium on Rendering 2026\n\
I. Gkioulekas and A. Jarabo\n\
(Guest Editors)\n\
COMPUTER GRAPHICS forum\n\
Volume 45 (2026), Number 4\n\
Volumetric Inverse Rendering via Neural Radiative Transfer\n\
Ntumba Elie Nsampi\n1\n, Adarsh Djeacoumar\n1\n1\n\
Max-Planck-Institut für Informatik\n";
        assert_eq!(
            parsed_title("2607.13695", text),
            "Volumetric Inverse Rendering via Neural Radiative Transfer"
        );

        let text = "alphaXiv: https://www.alphaxiv.org/abs/2612.01843\n\
GitHub: https://github.com/cgtuebingen/Fire-Bust3r\n\n\
Fire-Bust3r: Learning to Reconstruct and Resimulate Fire from a Single Video\n\
Tobias Sautter Jan-Niklas Dihlmann Hendrik P. A. Lensch\n\
University of Tübingen\n";
        assert_eq!(
            parsed_title("2612.01843", text),
            "Fire-Bust3r: Learning to Reconstruct and Resimulate Fire from a Single Video"
        );
    }

    #[test]
    fn title_ignores_body_headings_after_abstract() {
        // This report has no header heading; its first "# " is a figure caption
        // deep in the body, which used to become the title.
        let text = "alphaXiv: https://www.alphaxiv.org/abs/2611.16650\n\n\
Learning the Missing Derivative: Neural Multiple-Scattering Operators for\n\
Inverse Volume Rendering\n\
Sipeng Chen Shibo Li\n\
Florida State University\n\
Figure 1. Relighting a cloud under novel illumination\n\
Abstract\n\
We present a method.\n\
# family τ traj. scope generic cosine r\n";
        assert_eq!(
            parsed_title("2611.16650", text),
            "Learning the Missing Derivative: Neural Multiple-Scattering Operators for Inverse Volume Rendering"
        );
    }

    #[test]
    fn title_prefers_markdown_heading() {
        let text = "# Remote FGF Paper\nAlice Example, Bob Example\n2026-10-29 · 3 citations\n";
        assert_eq!(parsed_title("2610.40113", text), "Remote FGF Paper");
    }

    #[test]
    fn parses_remote_refs() {
        assert_eq!(
            parse_remote_ref("alphaxiv:2610.40113"),
            Some((Some("alphaxiv".into()), "2610.40113".into()))
        );
        assert_eq!(
            parse_remote_ref("10.1145/3306346.3323031"),
            Some((None, "10.1145/3306346.3323031".into()))
        );
        assert_eq!(
            parse_remote_ref("2212.06125"),
            Some((Some("alphaxiv".into()), "2212.06125".into()))
        );
        assert_eq!(parse_remote_ref("fractional gaussian fields"), None);
        assert_eq!(parse_remote_ref("alphaxiv:.."), None);
        assert_eq!(
            parse_remote_ref("https://arxiv.org/pdf/hep-th/9711200v2.pdf"),
            parse_remote_ref("alphaxiv:hep-th/9711200v2")
        );
        assert_eq!(
            parse_remote_ref("https://pubmed.ncbi.nlm.nih.gov/12345678/"),
            parse_remote_ref("pmid:12345678")
        );
    }

    #[test]
    fn distinguishes_abstract_only_from_full_text() {
        assert!(report_is_abstract_only(
            "# Title\nAlice Example\n2026-01-01\nDOI: 10.1/x\n\nA short abstract."
        ));
        let full = format!(
            "# Title\n\nI. INTRODUCTION\n\n{}\n\nReferences\n\n[1] A.",
            "body text ".repeat(500)
        );
        assert!(!report_is_abstract_only(&full));
    }

    #[test]
    fn extracts_pdf_url_from_openalex_shape() {
        let value = serde_json::json!({
            "best_oa_location": {"pdf_url": "https://example.org/paper.pdf"},
            "locations": []
        });
        assert_eq!(
            json_pdf_url(&value).as_deref(),
            Some("https://example.org/paper.pdf")
        );
    }

    #[test]
    fn versioned_promotions_detect_existing_work() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE works(work_id TEXT, arxiv_norm TEXT);
            INSERT INTO works VALUES ('example','2401.12345v1');",
        )
        .unwrap();
        let mut result = RemoteResult::new("alphaxiv", "2401.12345v2");
        result.arxiv_id = Some(result.id.clone());
        assert!(check_identifiers(&conn, &result)
            .unwrap_err()
            .to_string()
            .contains("example"));
    }

    #[test]
    fn safe_ids_keep_dots() {
        assert_eq!(
            safe_id("10.1145/3306346.3323031"),
            "10.1145_3306346.3323031"
        );
    }
}
