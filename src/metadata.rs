//! File discovery and best-effort metadata extraction.
//!
//! M1 deliberately does **not** convert PDFs.  Metadata comes from filename
//! conventions, Markdown front matter/headers, and an uncompressed PDF `/Info`
//! dictionary when one is present.  Missing metadata is tolerated.

use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result};
use regex::Regex;
use sha2::{Digest, Sha256};

use crate::text::{self, normalize, slugify};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Pdf,
    Md,
    Note,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Pdf => "pdf",
            Role::Md => "md",
            Role::Note => "note",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: PathBuf,
    pub role: Role,
    pub sha256: String,
    pub bytes: i64,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedMeta {
    pub title: Option<String>,
    pub title_alt: Option<String>,
    pub authors: Vec<String>,
    pub year: Option<i64>,
    pub venue: Option<String>,
    pub doi: Option<String>,
    pub arxiv: Option<String>,
    pub pages: Option<i64>,
    pub frontmatter_work_id: Option<String>,
    pub note: bool,
}

impl ParsedMeta {
    pub fn merge_missing_from(&mut self, other: &ParsedMeta) {
        if self.title.is_none() {
            self.title = other.title.clone();
        }
        if self.authors.is_empty() {
            self.authors = other.authors.clone();
        }
        if self.year.is_none() {
            self.year = other.year;
        }
        if self.venue.is_none() {
            self.venue = other.venue.clone();
        }
        if self.doi.is_none() {
            self.doi = other.doi.clone();
        }
        if self.arxiv.is_none() {
            self.arxiv = other.arxiv.clone();
        }
        if self.pages.is_none() {
            self.pages = other.pages;
        }
    }
}

/// Discover corpus files.
///
/// Policy (matches the M1 acceptance counts):
/// * `<root>/pdf/**`  -> PDF attachments (recursive)
/// * `<root>/md/**`   -> Markdown full text
/// * `<root>/notes/**`, `<root>/inbox/**` -> notes
/// * if none of those directories exist, walk `<root>` recursively
///
/// Hidden directories, `.git`, `gptex/` research logs, and dependency dirs are
/// never scanned because discovery is anchored on the directories above.
pub fn discover(root: &Path) -> Result<Vec<SourceFile>> {
    if !root.is_dir() {
        anyhow::bail!("corpus root {} is not a directory", root.display());
    }
    let mut found: Vec<(Role, PathBuf)> = Vec::new();
    let pdf = root.join("pdf");
    let md = root.join("md");
    let notes = root.join("notes");
    let inbox = root.join("inbox");
    let mut anchored = false;

    if pdf.is_dir() {
        anchored = true;
        collect_recursive(&pdf, "pdf", &mut found)?;
    }
    if md.is_dir() {
        anchored = true;
        collect_recursive(&md, "md", &mut found)?;
    }
    for dir in [&notes, &inbox] {
        if dir.is_dir() {
            anchored = true;
            collect_recursive(dir, "note", &mut found)?;
        }
    }
    if !anchored {
        collect_root(root, &mut found)?;
    }

    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut out = Vec::with_capacity(found.len());
    for (role, path) in found {
        let meta = fs::metadata(&path).with_context(|| format!("stat {}", path.display()))?;
        if !meta.is_file() {
            continue;
        }
        if meta.len() == 0 {
            // Empty placeholders are not useful assets; report nothing.
            continue;
        }
        let (sha256, bytes) = sha256_file(&path)?;
        out.push(SourceFile {
            path,
            role,
            sha256,
            bytes,
        });
    }
    Ok(out)
}

fn collect_recursive(dir: &Path, kind: &str, out: &mut Vec<(Role, PathBuf)>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || is_ignored_dir(&name) {
            continue;
        }
        let ft = entry.file_type()?;
        if ft.is_dir() {
            collect_recursive(&path, kind, out)?;
        } else if ft.is_file() {
            classify(&path, kind, out);
        }
    }
    Ok(())
}

fn collect_root(root: &Path, out: &mut Vec<(Role, PathBuf)>) -> Result<()> {
    for entry in fs::read_dir(root).with_context(|| format!("reading {}", root.display()))? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || is_ignored_dir(&name) || name == "gptex" {
            continue;
        }
        let ft = entry.file_type()?;
        if ft.is_dir() {
            collect_root(&path, out)?;
        } else if ft.is_file() {
            classify(&path, "md", out);
        }
    }
    Ok(())
}

fn is_ignored_dir(name: &str) -> bool {
    matches!(
        name,
        "target" | "node_modules" | ".venv" | "__pycache__" | "vendor"
    )
}

fn classify(path: &Path, default_kind: &str, out: &mut Vec<(Role, PathBuf)>) {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    match (default_kind, ext.as_deref()) {
        // `pdf/` is for PDF attachments only; adjacent derived .md files are
        // not counted as Markdown full text.
        ("pdf", Some("pdf")) => out.push((Role::Pdf, path.to_path_buf())),
        ("pdf", _) => {}
        (_, Some("pdf")) => out.push((Role::Pdf, path.to_path_buf())),
        (_, Some("md")) | (_, Some("markdown")) => out.push((
            if default_kind == "note" {
                Role::Note
            } else {
                Role::Md
            },
            path.to_path_buf(),
        )),
        _ => {}
    }
}

pub fn sha256_file(path: &Path) -> Result<(String, i64)> {
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total: i64 = 0;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as i64;
    }
    let digest = hasher.finalize();
    let hex = digest.iter().map(|b| format!("{b:02x}")).collect();
    Ok((hex, total))
}

pub fn parse_file(path: &Path, role: Role) -> Result<ParsedMeta> {
    let stem_meta = from_stem(path);
    match role {
        Role::Pdf => {
            let mut meta = parse_pdf_info(path)?;
            // PDF /Info titles are frequently garbage extracted from LaTeX
            // headers.  Prefer the descriptive filename unless it is weak and
            // the Info title looks clean.
            let stem_weak = stem_meta
                .title
                .as_deref()
                .map(|t| t.split_whitespace().count() < 2 || t.len() < 8)
                .unwrap_or(true);
            let info_ok = meta.title.as_deref().is_some_and(plausible_pdf_title);
            if stem_weak && info_ok {
                // keep Info title
            } else if let Some(t) = stem_meta.title.clone() {
                meta.title = Some(t);
            }
            if stem_meta.year.is_some() {
                meta.year = stem_meta.year;
            }
            meta.merge_missing_from(&stem_meta);
            Ok(meta)
        }
        Role::Md | Role::Note => {
            let text =
                fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
            let mut meta = parse_markdown(&text);
            if stem_meta.year.is_some() {
                meta.year = stem_meta.year;
            }
            // A Chinese translated title is kept as an alias; the filename
            // usually carries the original English title.
            if meta.title.as_deref().is_some_and(text::has_cjk) {
                if let Some(stem_title) = stem_meta.title.as_deref() {
                    if meaningful_english_title(stem_title) {
                        meta.title_alt = meta.title.take();
                        meta.title = Some(stem_title.to_string());
                    }
                }
            }
            meta.merge_missing_from(&stem_meta);
            if role == Role::Note {
                meta.note = true;
            }
            Ok(meta)
        }
    }
}

fn meaningful_english_title(title: &str) -> bool {
    if text::has_cjk(title) {
        return false;
    }
    let tokens: Vec<&str> = title.split_whitespace().collect();
    if tokens.len() < 2
        || tokens
            .last()
            .is_some_and(|t| t.chars().all(|c| c.is_ascii_digit()))
    {
        return false;
    }
    tokens
        .iter()
        .filter(|t| t.chars().filter(|c| c.is_alphabetic()).count() >= 3)
        .count()
        >= 2
}

fn from_stem(path: &Path) -> ParsedMeta {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let mut meta = ParsedMeta::default();
    if let Some((author, year, title_slug)) = text::parse_stem(stem) {
        let title = match title_slug.as_str() {
            "supp" | "supplement" | "supplemental" => "Supplemental Material".to_string(),
            _ => text::title_case(&title_slug),
        };
        meta.title = Some(title);
        meta.year = Some(year);
        meta.authors = vec![capitalize(&author)];
    } else {
        meta.title = Some(text::title_case(&stem.replace(['-', '_'], " ")));
    }
    meta
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn doi_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"10\.[0-9]{4,9}/[^\s"'<>,;]+"#).expect("doi regex"))
}

fn arxiv_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)arxiv[:\s/]*(?:abs/)?([0-9]{4}\.[0-9]{4,5}(?:v[0-9]+)?|[a-z-]+/[0-9]{7}(?:v[0-9]+)?)")
            .expect("arxiv regex")
    })
}

fn year_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(19|20)[0-9]{2}\b").expect("year regex"))
}

pub fn extract_doi(s: &str) -> Option<String> {
    doi_re()
        .find(s)
        .map(|m| text::normalize_doi(m.as_str()))
        .filter(|d| d.len() > 6)
}

pub fn extract_arxiv(s: &str) -> Option<String> {
    arxiv_re()
        .captures(s)
        .and_then(|c| c.get(1))
        .map(|m| text::normalize_arxiv(m.as_str()))
}

pub fn extract_year(s: &str) -> Option<i64> {
    year_re().find(s).and_then(|m| m.as_str().parse().ok())
}

/// Latest year in a text region.  Paper headers and references are fixed at
/// publication time, so the latest year is a better default than the first one
/// (figure captions often cite older work).
pub fn extract_year_latest(s: &str) -> Option<i64> {
    year_re()
        .find_iter(s)
        .filter_map(|m| m.as_str().parse::<i64>().ok())
        .max()
}

fn is_venue_line(line: &str) -> bool {
    let lower = line.to_lowercase();
    const MARKERS: &[&str] = &[
        "journal",
        "symposium",
        "proceedings",
        "conference",
        "eurographics",
        "siggraph",
        "acm tog",
        "guest editor",
        "volume ",
        "appears in",
        "to appear",
        "technical report",
        "permalink",
        "escholarship",
        "university",
        "department",
        "institute",
        "laboratory",
        "research ",
        "abstract",
        "keywords",
        "received ",
        "accepted ",
        "revised ",
        "www.",
        "http://",
        "https://",
        "doi:",
        "arxiv:",
        "copyright",
        "©",
        "uc san diego",
        "projet ",
        "inria",
        "irin",
        "irisa",
        "guest editors",
    ];
    MARKERS.iter().any(|m| lower.contains(m))
        || line.trim().eq_ignore_ascii_case("title")
        || line.trim().eq_ignore_ascii_case("authors")
        || line.trim().eq_ignore_ascii_case("publication date")
        || line.trim().eq_ignore_ascii_case("peer reviewed")
        || line.trim().eq_ignore_ascii_case("abstract")
}

fn has_bare_year(line: &str) -> bool {
    year_re().is_match(line)
}

fn plausible_pdf_title(title: &str) -> bool {
    let t = title.trim();
    if t.len() < 8 || t.len() > 250 {
        return false;
    }
    let lower = t.to_lowercase();
    const BAD: &[&str] = &[
        "fig.",
        "figure",
        "reference",
        "ours",
        "table",
        "microsoft word",
        "untitled",
        "acm reference format",
        "supplemental material",
        "supplement",
        "contents",
        "abstract",
        "keywords",
        "doi",
        "arxiv",
        "copyright",
    ];
    if BAD.iter().any(|b| lower.contains(b)) {
        return false;
    }
    if t.matches(' ').count() < 1 {
        return false;
    }
    let letters = t.chars().filter(|c| c.is_alphabetic()).count();
    let digits = t.chars().filter(|c| c.is_ascii_digit()).count();
    letters >= 8 && letters > digits * 3
}

fn choose_title(body: &[&str]) -> (String, usize) {
    let abstract_stop = body
        .iter()
        .position(|l| {
            let lower = normalize(l);
            lower.starts_with("abstract")
                || l.starts_with("摘要")
                || lower.starts_with("introduction")
        })
        .unwrap_or(body.len());
    let limit = body.len().min(18).min(abstract_stop.max(1));
    let mut best: Option<(f64, usize, String)> = None;
    for i in 0..limit {
        let raw = body[i].trim();
        let line = raw.trim_start_matches('#').trim();
        if line.len() < 8 || line.len() > 300 {
            continue;
        }
        let cjk = text::has_cjk(line);
        let words = line.split_whitespace().count();
        if !cjk && words < 2 {
            continue;
        }
        if cjk && line.chars().count() < 4 {
            continue;
        }
        if line.chars().all(|c| !c.is_lowercase()) && !cjk {
            continue; // ALL CAPS section header
        }
        let lower_line = line.to_lowercase();
        if lower_line.starts_with("figure ")
            || lower_line.starts_with("fig. ")
            || lower_line.starts_with("table ")
            || line.starts_with("图 ")
        {
            continue;
        }
        if line.ends_with(':') || is_venue_line(line) {
            continue;
        }
        if has_bare_year(line) {
            continue;
        }
        if looks_like_author_line(line) {
            continue;
        }
        let mut score = if cjk {
            // A translated title is normally the first line; figure captions
            // are later and should not win on length.
            44.0 - i as f64 * 6.0
        } else {
            (line.len().min(140) as f64) * 0.6
        };
        if i > 0 {
            score += 6.0;
        }
        if i > 2 {
            score -= (i as f64 - 2.0) * 6.0;
        }
        if line.contains('–') || line.contains(" - ") {
            score -= 4.0;
        }
        if line.to_lowercase().contains("report") {
            score -= 12.0;
        }
        if i + 1 < body.len() && title_continues(line, body[i + 1]) {
            score += 12.0;
        }
        if best.as_ref().map(|(s, _, _)| score > *s).unwrap_or(true) {
            best = Some((score, i, line.to_string()));
        }
    }
    let Some((_, idx, mut title)) = best else {
        return (String::new(), 0);
    };
    let mut last = idx;
    while last + 1 < body.len() && title_continues(&title, body[last + 1]) {
        last += 1;
        title.push(' ');
        title.push_str(body[last].trim_start_matches('#').trim());
    }
    (title, last)
}

fn looks_like_author_line(line: &str) -> bool {
    if line.contains("(cid:") || line.contains(", USA") || line.contains(", Switzerland") {
        return true;
    }
    // Translated Chinese papers often write "DARIO SEYB, 达特茅斯学院，美国".
    if text::has_cjk(line)
        && line.contains(',')
        && line.split(',').next().is_some_and(|n| {
            n.trim()
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_whitespace() || c == '\'' || c == '.')
        })
    {
        return true;
    }
    let parts: Vec<&str> = line
        .split([',', ';', '，', '、'])
        .flat_map(|p| p.split(" and "))
        .collect();
    let mut hits = 0;
    for part in parts {
        let cleaned = clean_name(part);
        let tokens: Vec<&str> = cleaned.split_whitespace().collect();
        if tokens.len() < 2 || tokens.len() > 4 {
            continue;
        }
        if tokens.iter().any(|t| {
            let lower = t.to_lowercase();
            AFFILIATION_WORDS.contains(&lower.as_str())
        }) {
            continue;
        }
        if tokens
            .iter()
            .all(|t| t.chars().next().is_some_and(|c| c.is_uppercase()))
            && tokens.iter().any(|t| t.len() >= 3)
        {
            hits += 1;
        }
    }
    hits >= 2 && line.len() < 120
}

fn parse_markdown(text: &str) -> ParsedMeta {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut meta = ParsedMeta::default();
    let lines: Vec<&str> = text.lines().collect();
    let mut body_start = 0usize;

    if lines.first().is_some_and(|l| l.trim() == "---") {
        let mut fm = Vec::new();
        for (i, line) in lines.iter().enumerate().skip(1) {
            if line.trim() == "---" {
                body_start = i + 1;
                break;
            }
            fm.push(*line);
        }
        parse_frontmatter(&fm, &mut meta);
    }

    let body: Vec<&str> = lines[body_start..]
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();

    // Title: pick the best candidate from the header region.  Journal
    // headers, author lists, and figure labels are common in extracted text.
    let (mut title, mut title_idx) = choose_title(&body);
    if title.is_empty() {
        if let Some(first) = body.first() {
            title = first.trim_start_matches('#').trim().to_string();
        }
    }
    if meta.title.is_none() && !title.is_empty() && title.len() <= 400 {
        meta.title = Some(title.clone());
    }
    // Chinese translation title followed by the English original.
    if text::has_cjk(&title) && title_idx + 1 < body.len() {
        let next = body[title_idx + 1].trim_start_matches('#').trim();
        if text::mostly_ascii(next)
            && next.split_whitespace().count() >= 3
            && !looks_like_author_line(next)
        {
            meta.title_alt = Some(title);
            meta.title = Some(next.to_string());
            title_idx += 1;
        }
    }

    // Authors: scan a bounded header region, one name per line.
    let scan_end = body.len().min(title_idx + 22);
    for line in &body[(title_idx + 1).min(body.len())..scan_end] {
        let lower = normalize(line);
        if lower.starts_with("abstract")
            || line.starts_with("摘要")
            || line.starts_with("图 ")
            || line.starts_with("Figure ")
            || lower.starts_with("keywords")
            || line.len() > 300
        {
            break;
        }
        if line.chars().next().is_some_and(|c| c.is_ascii_digit()) || line.contains("(cid:") {
            continue;
        }
        if meta.authors.len() >= 10 {
            break;
        }
        if let Some(name) = first_person_name(line) {
            if !meta
                .authors
                .iter()
                .any(|a| normalize(a) == normalize(&name))
            {
                meta.authors.push(name);
            }
        }
    }

    let head: String = text.chars().take(12000).collect();
    if meta.year.is_none() {
        meta.year = extract_year_latest(&head);
    }
    if meta.doi.is_none() {
        meta.doi = extract_doi(&head);
    }
    if meta.arxiv.is_none() {
        meta.arxiv = extract_arxiv(&head);
    }
    meta
}

fn parse_frontmatter(lines: &[&str], meta: &mut ParsedMeta) {
    let mut in_authors = false;
    for line in lines {
        let trimmed = line.trim();
        if let Some(item) = trimmed.strip_prefix("- ") {
            if in_authors {
                let name = item.trim().trim_matches(['"', '\'']);
                if !name.is_empty() {
                    meta.authors.push(name.to_string());
                }
            }
            continue;
        }
        in_authors = false;
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().trim_matches(['"', '\''].as_ref());
        if value.is_empty() {
            if key == "authors" || key == "author" {
                in_authors = true;
            }
            continue;
        }
        match key.as_str() {
            "title" => meta.title = Some(value.to_string()),
            "author" | "authors" => {
                for part in value.split([',', '，', ';', '、']) {
                    let p = part.trim().trim_matches(['"', '\'']);
                    if !p.is_empty() {
                        meta.authors.push(p.to_string());
                    }
                }
            }
            "year" => meta.year = value.parse().ok().or_else(|| extract_year(value)),
            "date" => meta.year = meta.year.or_else(|| extract_year(value)),
            "doi" => meta.doi = Some(text::normalize_doi(value)),
            "arxiv" | "arxiv_id" => meta.arxiv = Some(text::normalize_arxiv(value)),
            "venue" | "journal" | "booktitle" => meta.venue = Some(value.to_string()),
            "work_id" | "paperlit_id" => meta.frontmatter_work_id = Some(value.to_string()),
            "type" if value.eq_ignore_ascii_case("note") => meta.note = true,
            _ => {}
        }
    }
}

fn title_continues(title: &str, next: &str) -> bool {
    let t = title.trim();
    let next = next.trim_start_matches('#').trim();
    if next.is_empty() || next.len() > 120 || next.contains(',') {
        return false;
    }
    let last = t
        .split_whitespace()
        .last()
        .unwrap_or("")
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    const CONNECTORS: &[&str] = &[
        "of", "the", "and", "for", "in", "on", "to", "with", "from", "as", "via", "a", "an",
    ];
    CONNECTORS.contains(&last.as_str())
}

const AFFILIATION_WORDS: &[&str] = &[
    "university",
    "college",
    "department",
    "dept",
    "research",
    "institute",
    "institution",
    "school",
    "laboratory",
    "lab",
    "inc",
    "ltd",
    "corp",
    "corporation",
    "company",
    "studies",
    "science",
    "sciences",
    "engineering",
    "computer",
    "usa",
    "uk",
    "switzerland",
    "germany",
    "china",
    "canada",
    "france",
    "japan",
    "korea",
    "australia",
    "netherlands",
    "meta",
    "nvidia",
    "google",
    "microsoft",
    "adobe",
    "disney",
    "autodesk",
    "valve",
    "state",
    "key",
    "national",
    "editor",
    "editors",
    "guest",
    "technical",
    "reports",
    "report",
    "projet",
    "inria",
    "irin",
    "journal",
    "spectroscopy",
    "proceedings",
    "conference",
    "symposium",
    "volume",
    "title",
    "authors",
    "abstract",
    "keywords",
    "uc",
    "san",
    "diego",
    "toronto",
    "zurich",
    "zürich",
    "goddard",
    "los",
    "alamos",
    "nasa",
    "authorization",
    "hal",
    "cnrs",
    "inria",
    "uni",
    "versity",
    "lab",
    "labs",
];

/// Extract the first plausible person name from an author line.  This is
/// heuristic and only used for display/FTS/linking, never for identity claims.
fn first_person_name(line: &str) -> Option<String> {
    if let Some(swapped) = surname_first_name(line) {
        return Some(swapped);
    }
    for segment in line
        .split([',', '，', ';', '、'])
        .flat_map(|p| p.split(" and "))
    {
        let cleaned = clean_name(segment);
        if cleaned.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = cleaned.split_whitespace().collect();
        if tokens.is_empty() || tokens.len() > 4 {
            continue;
        }
        if tokens.iter().any(|t| {
            let lower = t.to_lowercase();
            AFFILIATION_WORDS.contains(&lower.as_str()) || lower.len() == 1
        }) {
            continue;
        }
        let all_name_chars = tokens.iter().all(|t| {
            t.chars()
                .all(|c| c.is_alphabetic() || matches!(c, '-' | '\'' | '.'))
        });
        if !all_name_chars {
            continue;
        }
        let all_caps = cleaned
            .chars()
            .filter(|c| c.is_alphabetic())
            .all(|c| !c.is_alphabetic() || c.is_uppercase());
        let starts_upper = tokens
            .iter()
            .all(|t| t.chars().next().is_some_and(|c| c.is_uppercase()));
        if !(starts_upper || all_caps) {
            continue;
        }
        if tokens.len() == 1 && !all_caps {
            continue;
        }
        return Some(
            tokens
                .iter()
                .map(|t| {
                    if all_caps {
                        capitalize(&t.to_lowercase())
                    } else {
                        t.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join(" "),
        );
    }
    None
}

/// Handle "Surname, Given Names" (common in library metadata).
fn surname_first_name(line: &str) -> Option<String> {
    let parts: Vec<&str> = line.split(',').collect();
    if parts.len() != 2 {
        return None;
    }
    let left = clean_name(parts[0]);
    let right = clean_name(parts[1]);
    let lt: Vec<&str> = left.split_whitespace().collect();
    let rt: Vec<&str> = right.split_whitespace().collect();
    if lt.is_empty() || lt.len() > 2 || rt.is_empty() || rt.len() > 3 {
        return None;
    }
    let ok = lt.iter().chain(rt.iter()).all(|t| {
        t.chars().next().is_some_and(|c| c.is_uppercase())
            && !AFFILIATION_WORDS.contains(&t.to_lowercase().as_str())
    });
    if !ok {
        return None;
    }
    Some(format!("{} {}", right, left))
}

fn clean_name(s: &str) -> String {
    let s = s
        .trim()
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .trim();
    let s: String = s
        .chars()
        .filter(|c| c.is_alphabetic() || c.is_whitespace() || matches!(c, '-' | '\'' | '.'))
        .collect();
    s.trim().to_string()
}

fn parse_pdf_info(path: &Path) -> Result<ParsedMeta> {
    let mut buf = Vec::new();
    {
        let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let reader = BufReader::new(file);
        reader.take(256 * 1024).read_to_end(&mut buf)?;
    }
    let raw = String::from_utf8_lossy(&buf);
    let mut meta = ParsedMeta::default();

    for key in ["Title", "Author"] {
        if let Some(value) = pdf_info_value(&raw, key) {
            let value = value.trim();
            if value.is_empty() || value.eq_ignore_ascii_case("untitled") {
                continue;
            }
            if key == "Title" {
                meta.title = Some(value.to_string());
            } else {
                for part in value.split([';', ',', '，']) {
                    let p = part.trim();
                    if !p.is_empty() {
                        meta.authors.push(p.to_string());
                    }
                }
            }
        }
    }

    if let Some(pos) = raw.find("/CreationDate") {
        let tail = &raw[pos..(pos + 80).min(raw.len())];
        meta.year = extract_year(tail);
    }
    Ok(meta)
}

fn pdf_info_value(raw: &str, key: &str) -> Option<String> {
    let needle = format!("/{key}");
    let start = raw.find(&needle)? + needle.len();
    let rest = raw[start..].trim_start();
    if let Some(hex) = rest.strip_prefix('<') {
        let end = hex.find('>')?;
        let digits: String = hex[..end]
            .chars()
            .filter(|c| c.is_ascii_hexdigit())
            .collect();
        return Some(decode_pdf_hex(&digits));
    }
    if let Some(inner) = rest.strip_prefix('(') {
        let mut out = String::new();
        let mut chars = inner.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some(d @ '0'..='7') => {
                        let mut oct = String::from(d);
                        for _ in 0..2 {
                            if let Some(n @ '0'..='7') = chars.peek().copied() {
                                oct.push(n);
                                chars.next();
                            }
                        }
                        if let Ok(v) = u8::from_str_radix(&oct, 8) {
                            out.push(v as char);
                        }
                    }
                    Some(other) => out.push(other),
                    None => break,
                },
                ')' => break,
                other => out.push(other),
            }
        }
        return Some(out.trim().to_string());
    }
    None
}

fn decode_pdf_hex(digits: &str) -> String {
    let cleaned: String = if digits.len() % 2 == 1 {
        format!("{digits}0")
    } else {
        digits.to_string()
    };
    let bytes: Vec<u8> = cleaned
        .as_bytes()
        .chunks(2)
        .filter_map(|c| {
            std::str::from_utf8(c)
                .ok()
                .and_then(|s| u8::from_str_radix(s, 16).ok())
        })
        .collect();
    if bytes.starts_with(&[0xfe, 0xff]) {
        let units: Vec<u16> = bytes[2..]
            .chunks(2)
            .filter_map(|c| {
                if c.len() == 2 {
                    Some(u16::from_be_bytes([c[0], c[1]]))
                } else {
                    None
                }
            })
            .collect();
        String::from_utf16_lossy(&units).trim().to_string()
    } else {
        String::from_utf8_lossy(&bytes).trim().to_string()
    }
}

/// Stable, readable fallback id pieces.
pub fn slug_for_id(title: &str) -> String {
    let s = slugify(title);
    if s.is_empty() {
        "untitled".to_string()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frontmatter_and_title() {
        let md = "---\ntitle: GPIS 详解\nauthors: 张三, 李四\nyear: 2024\ndoi: 10.1000/xyz\n---\n\n正文\n";
        let m = parse_markdown(md);
        assert_eq!(m.title.as_deref(), Some("GPIS 详解"));
        assert_eq!(m.authors, vec!["张三", "李四"]);
        assert_eq!(m.year, Some(2024));
        assert_eq!(m.doi.as_deref(), Some("10.1000/xyz"));
    }

    #[test]
    fn picks_english_title_under_chinese_translation() {
        let md = "从微面元到参与介质：基于随机几何的光传输统一理论\n\nFrom Microfacets to Participating Media: A Unified Theory\n\nDARIO SEYB, Dartmouth College, USA\n";
        let m = parse_markdown(md);
        assert_eq!(
            m.title.as_deref(),
            Some("From Microfacets to Participating Media: A Unified Theory")
        );
        assert_eq!(
            m.title_alt.as_deref(),
            Some("从微面元到参与介质：基于随机几何的光传输统一理论")
        );
        assert_eq!(m.authors.first().map(String::as_str), Some("Dario Seyb"));
    }

    #[test]
    fn extracts_doi_and_arxiv() {
        assert_eq!(
            extract_doi("see https://doi.org/10.1145/3306346.3323031.").as_deref(),
            Some("10.1145/3306346.3323031")
        );
        assert_eq!(
            extract_doi("10.1016/S0022-4073(03)00224-0").as_deref(),
            Some("10.1016/s0022-4073(03)00224-0")
        );
        assert_eq!(
            extract_arxiv("arXiv:2212.06125").as_deref(),
            Some("2212.06125")
        );
    }

    #[test]
    fn reads_uncompressed_pdf_info() {
        let raw = "%PDF-1.4\n1 0 obj << /Title (From Microfacets to Participating Media) /Author (Dario Seyb) /CreationDate (D:20240101000000Z) >>";
        let title = pdf_info_value(raw, "Title");
        assert_eq!(
            title.as_deref(),
            Some("From Microfacets to Participating Media")
        );
        assert_eq!(pdf_info_value(raw, "Author").as_deref(), Some("Dario Seyb"));
    }
}
