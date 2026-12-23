//! Read-only corpus ingest, grouping, and catalog writes.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::config::Config;
use crate::db::{
    self, file_id_for_path, load_work, now, open_optional_readonly, open_or_create, record_event,
};
use crate::metadata::{self, ParsedMeta, Role};
use crate::model::Kind;
use crate::text::{self, normalize};

#[derive(Debug, Clone)]
pub struct IngestOptions {
    pub root: PathBuf,
    pub dry_run: bool,
    pub convert: bool,
    pub write_md: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DuplicateGroup {
    pub sha256: String,
    pub bytes: i64,
    pub paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkSummary {
    pub work_id: String,
    pub kind: String,
    pub title: String,
    pub year: Option<i64>,
    pub files: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct IngestReport {
    pub dry_run: bool,
    pub corpus_root: PathBuf,
    pub pdf_files: usize,
    pub md_files: usize,
    pub note_files: usize,
    pub works: usize,
    pub paper_works: usize,
    pub note_works: usize,
    pub new_works: usize,
    pub new_files: usize,
    pub updated_files: usize,
    pub unchanged_files: usize,
    pub converted: usize,
    pub would_convert: usize,
    pub conversion_failures: usize,
    pub low_quality_texts: usize,
    pub duplicates: Vec<DuplicateGroup>,
    pub missing_text: Vec<String>,
    pub problems: Vec<String>,
    pub work_summaries: Vec<WorkSummary>,
}

impl IngestReport {
    pub fn human(&self) -> String {
        let mut out = String::new();
        let mode = if self.dry_run {
            "dry-run (no writes)"
        } else {
            "ingest"
        };
        out.push_str(&format!(
            "paperlit {mode}: {}\n",
            self.corpus_root.display()
        ));
        out.push_str(&format!(
            "  discovered: {} pdf, {} md, {} note\n",
            self.pdf_files, self.md_files, self.note_files
        ));
        out.push_str(&format!(
            "  works: {} ({} paper, {} note)\n",
            self.works, self.paper_works, self.note_works
        ));
        out.push_str(&format!(
            "  files: {} new, {} updated, {} unchanged\n",
            self.new_files, self.updated_files, self.unchanged_files
        ));
        if self.converted > 0 || self.would_convert > 0 || self.conversion_failures > 0 {
            out.push_str(&format!(
                "  pdf->md: {} converted, {} would convert, {} failed, {} low-quality\n",
                self.converted,
                self.would_convert,
                self.conversion_failures,
                self.low_quality_texts
            ));
        }
        if !self.duplicates.is_empty() {
            out.push_str(&format!("  duplicate hashes: {}\n", self.duplicates.len()));
            for d in &self.duplicates {
                out.push_str(&format!(
                    "    {} ({} bytes)\n",
                    &d.sha256[..12.min(d.sha256.len())],
                    d.bytes
                ));
                for p in &d.paths {
                    out.push_str(&format!("      {}\n", p.display()));
                }
            }
        }
        if !self.missing_text.is_empty() {
            out.push_str(&format!("  missing text: {}\n", self.missing_text.len()));
            for w in self.missing_text.iter().take(10) {
                out.push_str(&format!("    {w}\n"));
            }
            if self.missing_text.len() > 10 {
                out.push_str("    ...\n");
            }
        }
        for p in &self.problems {
            out.push_str(&format!("  problem: {p}\n"));
        }
        out
    }
}

#[derive(Debug, Clone)]
struct DraftFile {
    path: PathBuf,
    role: Role,
    sha256: String,
    bytes: i64,
    meta: ParsedMeta,
    text_status: Option<String>,
    text_quality: Option<String>,
    pages: Option<i64>,
}

#[derive(Debug, Clone)]
struct DraftWork {
    work_id: Option<String>,
    kind: Kind,
    title: String,
    title_alt: Option<String>,
    authors: Vec<String>,
    year: Option<i64>,
    venue: Option<String>,
    doi: Option<String>,
    arxiv: Option<String>,
    files: Vec<DraftFile>,
    stem_keys: BTreeSet<String>,
    aliases: BTreeSet<(String, String)>,
}

impl DraftWork {
    fn new(kind: Kind, meta: &ParsedMeta, file: &DraftFile) -> Result<Self> {
        let title = meta
            .title
            .clone()
            .unwrap_or_else(|| format!("Untitled {}", file.path.display()));
        let mut draft = Self {
            work_id: None,
            kind,
            title,
            title_alt: meta.title_alt.clone(),
            authors: meta.authors.clone(),
            year: meta.year,
            venue: meta.venue.clone(),
            doi: meta.doi.clone(),
            arxiv: meta.arxiv.clone(),
            files: Vec::new(),
            stem_keys: BTreeSet::new(),
            aliases: BTreeSet::new(),
        };
        draft.add_file(file.clone());
        Ok(draft)
    }

    fn add_file(&mut self, file: DraftFile) {
        if let Some(stem) = file.path.file_stem().and_then(|s| s.to_str()) {
            let norm = normalize(stem);
            self.stem_keys.insert(norm);
            if let Some(first) = stem.split(['-', '_']).next() {
                if first.len() > 2 {
                    self.stem_keys.insert(normalize(first));
                }
            }
        }
        if let Some(alt) = &file.meta.title_alt {
            self.aliases.insert((alt.clone(), "title".into()));
        }
        self.files.push(file);
    }

    fn merge_markdown_meta(&mut self, meta: &ParsedMeta) {
        if let Some(title) = &meta.title {
            self.title = title.clone();
        }
        if !meta.authors.is_empty() {
            self.authors = meta.authors.clone();
        }
        if meta.year.is_some() {
            self.year = meta.year;
        }
        if meta.venue.is_some() {
            self.venue = meta.venue.clone();
        }
        if meta.doi.is_some() {
            self.doi = meta.doi.clone();
        }
        if meta.arxiv.is_some() {
            self.arxiv = meta.arxiv.clone();
        }
        if meta.title_alt.is_some() {
            self.title_alt = meta.title_alt.clone();
        }
    }

    fn has_role(&self, role: Role) -> bool {
        self.files.iter().any(|f| f.role == role)
    }

    fn author_surnames(&self) -> HashSet<String> {
        let mut out = HashSet::new();
        for author in &self.authors {
            if let Some(s) = surname(author) {
                out.insert(s);
            }
        }
        out
    }

    fn finalize_id(&mut self, used: &mut HashSet<String>) {
        let stem_author = self.files.iter().find_map(|f| {
            f.path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(text::parse_stem)
                .map(|(a, _, _)| a)
        });
        let mut author = self
            .authors
            .first()
            .and_then(|a| surname(a))
            .or_else(|| stem_author.clone());
        // Extracted PDF metadata often appends an affiliation marker
        // ("Davisa") to the surname; prefer the filename's clean form.
        if let (Some(stem), Some(md_author)) = (&stem_author, &author) {
            if md_author.starts_with(stem.as_str())
                && md_author.len() <= stem.len() + 1
                && md_author != stem
            {
                author = Some(stem.clone());
            }
        }
        let year = self.year.or_else(|| {
            self.files.iter().find_map(|f| {
                f.path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(text::parse_stem)
                    .map(|(_, y, _)| y)
            })
        });
        let acr = text::acronym(&self.title, 3);
        let base = match (author, year) {
            (Some(a), Some(y)) => format!("{a}{y}{acr}"),
            _ => {
                // Notes without author/year use the filename stem: it is more
                // stable and CLI-friendly than a Chinese display title.
                let stem_slug = self
                    .files
                    .first()
                    .and_then(|f| f.path.file_stem())
                    .and_then(|s| s.to_str())
                    .map(text::slugify)
                    .filter(|s| !s.is_empty());
                let slug = stem_slug.unwrap_or_else(|| metadata::slug_for_id(&self.title));
                format!("{}-{}", self.kind.as_str(), slug)
            }
        };
        let mut id = base.clone();
        let mut n = 2;
        while used.contains(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        used.insert(id.clone());
        self.work_id = Some(id);
    }

    fn all_aliases(&self, work_id: &str) -> Vec<(String, String)> {
        let mut set = self.aliases.clone();
        set.insert((work_id.to_string(), "work_id".into()));
        set.insert((self.title.clone(), "title".into()));
        if let Some(alt) = &self.title_alt {
            set.insert((alt.clone(), "title".into()));
        }
        for f in &self.files {
            if let Some(name) = f.path.file_name().and_then(|s| s.to_str()) {
                set.insert((name.to_string(), "filename".into()));
            }
            if let Some(stem) = f.path.file_stem().and_then(|s| s.to_str()) {
                set.insert((stem.to_string(), "filename".into()));
                if let Some(first) = stem.split(['-', '_']).next() {
                    if first.len() > 2 {
                        set.insert((first.to_string(), "filename".into()));
                    }
                }
                if let Some((author, year, _)) = text::parse_stem(stem) {
                    set.insert((format!("{author}{year}"), "filename".into()));
                }
            }
            if let Some(doi) = &f.meta.doi {
                set.insert((doi.clone(), "doi".into()));
            }
            if let Some(arxiv) = &f.meta.arxiv {
                set.insert((arxiv.clone(), "arxiv".into()));
            }
        }
        if let (Some(a), Some(y)) = (self.authors.first().and_then(|a| surname(a)), self.year) {
            set.insert((format!("{a}{y}"), "author-year".into()));
        }
        set.into_iter()
            .filter(|(a, _)| !a.trim().is_empty())
            .collect()
    }
}

#[derive(Debug, Default)]
struct Existing {
    path_work: HashMap<String, (String, String)>, // path -> (work_id, sha)
    work_ids: HashSet<String>,
    archived: HashSet<String>,
    dois: HashMap<String, String>,
    arxivs: HashMap<String, String>,
}

fn load_existing(conn: Option<&Connection>) -> Result<Existing> {
    let mut ex = Existing::default();
    let Some(conn) = conn else { return Ok(ex) };
    let mut stmt = conn.prepare("SELECT path, work_id, sha256 FROM files")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    for row in rows {
        let (path, work_id, sha) = row?;
        ex.path_work.insert(path, (work_id, sha));
    }
    // IDs remain reserved even without any files or external identifiers.
    let mut stmt = conn.prepare("SELECT work_id, doi_norm, arxiv_norm, status FROM works")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    for row in rows {
        let (work_id, doi, arxiv, status) = row?;
        ex.work_ids.insert(work_id.clone());
        if status == "archived" {
            ex.archived.insert(work_id.clone());
        }
        if let Some(doi) = doi {
            ex.dois.insert(doi, work_id.clone());
        }
        if let Some(arxiv) = arxiv {
            ex.arxivs.insert(arxiv, work_id);
        }
    }
    Ok(ex)
}

struct Plan {
    drafts: Vec<DraftWork>,
    duplicates: Vec<DuplicateGroup>,
    problems: Vec<String>,
    pdf_files: usize,
    md_files: usize,
    note_files: usize,
}

/// Build the in-memory plan without touching the catalog.
fn build_plan(root: &Path, existing: &Existing) -> Result<Plan> {
    let sources = metadata::discover(root)?;
    let pdf_files = sources.iter().filter(|s| s.role == Role::Pdf).count();
    let md_files = sources.iter().filter(|s| s.role == Role::Md).count();
    let note_files = sources.iter().filter(|s| s.role == Role::Note).count();

    let mut drafts: Vec<DraftWork> = Vec::new();
    let mut problems = Vec::new();
    let mut by_sha: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();

    for src in &sources {
        by_sha
            .entry(src.sha256.clone())
            .or_default()
            .push(src.path.clone());

        let meta = metadata::parse_file(&src.path, src.role)
            .with_context(|| format!("reading metadata for {}", src.path.display()))?;
        let text_status = match src.role {
            Role::Pdf => None,
            Role::Md | Role::Note => Some("available".to_string()),
        };
        let file = DraftFile {
            path: src.path.clone(),
            role: src.role,
            sha256: src.sha256.clone(),
            bytes: src.bytes,
            meta: meta.clone(),
            text_status,
            text_quality: None,
            pages: None,
        };

        if src.role == Role::Pdf {
            let stem_key = src
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(normalize)
                .unwrap_or_default();
            let existing_idx = drafts
                .iter()
                .position(|d| d.kind == Kind::Paper && d.stem_keys.contains(&stem_key));
            match existing_idx {
                Some(i) => drafts[i].add_file(file),
                None => drafts.push(DraftWork::new(Kind::Paper, &meta, &file)?),
            }
        } else {
            match link_markdown(&meta, &src.path, &drafts) {
                Some(i) => {
                    drafts[i].merge_markdown_meta(&meta);
                    drafts[i].add_file(file);
                }
                None => {
                    let kind = Kind::Note;
                    drafts.push(DraftWork::new(kind, &meta, &file)?);
                }
            }
        }
    }

    // Assign immutable work ids.  Existing file paths win over regenerated ids.
    let mut used: HashSet<String> = existing.work_ids.clone();
    for draft in &mut drafts {
        let mut inherited: Option<String> = None;
        for f in &draft.files {
            let key = f.path.to_string_lossy().to_string();
            if let Some((work_id, _)) = existing.path_work.get(&key) {
                inherited = Some(work_id.clone());
                break;
            }
        }
        if let Some(id) = inherited {
            draft.work_id = Some(id.clone());
            used.insert(id);
        }
    }
    drafts.retain(|draft| {
        !draft
            .work_id
            .as_ref()
            .is_some_and(|id| existing.archived.contains(id))
    });
    for draft in &mut drafts {
        if draft.work_id.is_none() {
            draft.finalize_id(&mut used);
        }
    }

    let duplicates = by_sha
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .map(|(sha256, paths)| DuplicateGroup {
            bytes: fs::metadata(&paths[0]).map(|m| m.len() as i64).unwrap_or(0),
            sha256,
            paths,
        })
        .collect::<Vec<_>>();

    // A project can change between runs; keep the report honest.
    for draft in &drafts {
        if draft.doi.is_none() && draft.arxiv.is_none() && draft.kind == Kind::Paper {
            // Not an error, just useful diagnostics.
            if draft.authors.is_empty() {
                problems.push(format!(
                    "{}: no author metadata ({} files)",
                    draft.work_id.as_deref().unwrap_or("?"),
                    draft.files.len()
                ));
            }
        }
    }

    Ok(Plan {
        drafts,
        duplicates,
        problems,
        pdf_files,
        md_files,
        note_files,
    })
}

fn link_markdown(meta: &ParsedMeta, path: &Path, drafts: &[DraftWork]) -> Option<usize> {
    let stem = path.file_stem().and_then(|s| s.to_str())?;
    let stem_key = normalize(stem);

    // 1. Exact filename stem (the common case: foo.pdf <-> foo.md).
    if let Some(i) = drafts.iter().position(|d| d.stem_keys.contains(&stem_key)) {
        return Some(i);
    }

    // 2. DOI match.
    if let Some(doi) = &meta.doi {
        if let Some(i) = drafts.iter().position(|d| {
            d.doi
                .as_deref()
                .is_some_and(|x| text::normalize_doi(x) == text::normalize_doi(doi))
        }) {
            return Some(i);
        }
    }

    // 3. First author surname (+ year when known) against filename tokens.
    let md_surname = meta
        .authors
        .first()
        .and_then(|a| surname(a))
        .or_else(|| text::parse_stem(stem).map(|(a, _, _)| a));
    if let Some(surname) = md_surname {
        let candidates: Vec<usize> = drafts
            .iter()
            .enumerate()
            .filter(|(_, d)| d.kind == Kind::Paper)
            .filter(|(_, d)| {
                d.stem_keys.iter().any(|k| k.contains(&surname))
                    || d.author_surnames().contains(&surname)
            })
            .filter(|(_, d)| match (meta.year, d.year) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            })
            .map(|(i, _)| i)
            .collect();
        if candidates.len() == 1 {
            return Some(candidates[0]);
        }
        if candidates.len() > 1 {
            // Disambiguate with title similarity, otherwise refuse to guess.
            let best = candidates
                .into_iter()
                .filter_map(|i| {
                    let sim = text::token_jaccard(
                        &meta.title.clone().unwrap_or_default(),
                        &drafts[i].title,
                    );
                    (sim >= 0.6).then_some((i, sim))
                })
                .max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((i, _)) = best {
                return Some(i);
            }
        }
    }

    // 4. Title similarity.
    if let Some(title) = &meta.title {
        let mut scored: Vec<(usize, f64)> = drafts
            .iter()
            .enumerate()
            .map(|(i, d)| (i, text::token_jaccard(title, &d.title)))
            .filter(|(_, s)| *s >= 0.65)
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        if scored.len() == 1
            || scored
                .first()
                .zip(scored.get(1))
                .is_some_and(|(a, b)| a.1 > b.1 + 0.1)
        {
            return scored.first().map(|(i, _)| *i);
        }
    }
    None
}

fn surname(name: &str) -> Option<String> {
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

fn attach_text_file(draft: &mut DraftWork, path: &Path) -> Result<bool> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("reading derived text {}", path.display()))?;
    let pages = crate::convert::count_pages(&text);
    let (status, quality) = crate::convert::assess_quality(&text, pages);
    let (sha256, bytes) = metadata::sha256_file(path)?;
    let low = status == "low_quality";
    draft.add_file(DraftFile {
        path: path.to_path_buf(),
        role: Role::Md,
        sha256,
        bytes,
        meta: ParsedMeta::default(),
        text_status: Some(status),
        text_quality: quality,
        pages,
    });
    Ok(low)
}

pub fn ingest(cfg: &Config, opts: &IngestOptions) -> Result<IngestReport> {
    let conn_opt = open_optional_readonly(&cfg.db_path())?;
    let existing = load_existing(conn_opt.as_ref())?;
    drop(conn_opt);
    let plan = build_plan(&opts.root, &existing)?;
    let mut drafts = plan.drafts;
    let duplicates = plan.duplicates;
    let mut problems = plan.problems;
    let pdf_files = plan.pdf_files;
    let md_files = plan.md_files;
    let note_files = plan.note_files;

    let mut converted = 0usize;
    let mut would_convert = 0usize;
    let mut conversion_failures = 0usize;
    let mut low_quality_texts = 0usize;
    let convert_opts = crate::convert::ConvertOptions {
        write_md: opts.write_md,
        data_dir: cfg.data_dir.clone(),
        corpus_root: opts.root.clone(),
    };

    {
        for draft in &mut drafts {
            if draft.kind != Kind::Paper || draft.has_role(Role::Md) {
                continue;
            }
            let Some(pdf) = draft
                .files
                .iter()
                .find(|f| f.role == Role::Pdf)
                .map(|f| f.path.clone())
            else {
                continue;
            };
            let work_id = draft.work_id.clone().unwrap_or_default();
            let target = crate::convert::target_path(&convert_opts, &work_id, &pdf);

            if target.exists() {
                match attach_text_file(draft, &target) {
                    Ok(low) => {
                        if low {
                            low_quality_texts += 1;
                        }
                        continue;
                    }
                    Err(err) => {
                        problems.push(format!(
                            "{work_id}: existing derived text {} unreadable: {err}",
                            target.display()
                        ));
                        continue;
                    }
                }
            }
            if !opts.convert {
                continue;
            }
            if opts.dry_run {
                would_convert += 1;
                continue;
            }
            match crate::convert::convert_pdf(&pdf, &target) {
                Ok(c) => {
                    if c.text_status == "low_quality" {
                        low_quality_texts += 1;
                    }
                    converted += 1;
                    draft.add_file(DraftFile {
                        path: c.path,
                        role: Role::Md,
                        sha256: c.sha256,
                        bytes: c.bytes,
                        meta: ParsedMeta::default(),
                        text_status: Some(c.text_status),
                        text_quality: c.text_quality,
                        pages: c.pages,
                    });
                }
                Err(err) => {
                    conversion_failures += 1;
                    problems.push(format!(
                        "{work_id}: PDF conversion failed for {}: {err}",
                        pdf.display()
                    ));
                }
            }
        }
    }

    let mut missing_text = Vec::new();
    let mut work_summaries = Vec::new();
    for d in &drafts {
        let id = d.work_id.clone().unwrap_or_default();
        if d.kind == Kind::Paper && !d.has_role(Role::Md) {
            missing_text.push(format!("{id}: {}", d.title));
        }
        work_summaries.push(WorkSummary {
            work_id: id,
            kind: d.kind.as_str().to_string(),
            title: d.title.clone(),
            year: d.year,
            files: d.files.len(),
        });
    }

    let mut new_works = 0usize;
    let mut new_files = 0usize;
    let mut updated_files = 0usize;
    let mut unchanged_files = 0usize;
    for d in &drafts {
        if !d
            .work_id
            .as_ref()
            .is_some_and(|id| existing.work_ids.contains(id))
        {
            new_works += 1;
        }
        for f in &d.files {
            let key = f.path.to_string_lossy().to_string();
            match existing.path_work.get(&key) {
                None => new_files += 1,
                Some((_, sha)) if sha != &f.sha256 => updated_files += 1,
                Some(_) => unchanged_files += 1,
            }
        }
    }

    let mut report = IngestReport {
        dry_run: opts.dry_run,
        corpus_root: opts.root.clone(),
        pdf_files,
        md_files,
        note_files,
        works: drafts.len(),
        paper_works: drafts.iter().filter(|d| d.kind == Kind::Paper).count(),
        note_works: drafts.iter().filter(|d| d.kind == Kind::Note).count(),
        new_works,
        new_files,
        updated_files,
        unchanged_files,
        converted,
        would_convert,
        conversion_failures,
        low_quality_texts,
        duplicates,
        missing_text,
        problems,
        work_summaries,
    };

    if opts.dry_run {
        return Ok(report);
    }

    let mut conn = open_or_create(&cfg.db_path())?;
    let tx = conn.transaction()?;
    let ts = now();
    let mut doi_owner: HashMap<String, String> = existing.dois.clone();
    let mut arxiv_owner: HashMap<String, String> = existing.arxivs.clone();

    for d in &drafts {
        let work_id = d.work_id.clone().expect("finalized work id");
        let (existed, manual): (bool, bool) = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM works WHERE work_id=?1 AND status<>'archived'),
                    EXISTS(SELECT 1 FROM meta WHERE key='manual-metadata:' || ?1)",
            params![work_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        anyhow::ensure!(
            existed == existing.work_ids.contains(&work_id),
            "work {work_id} changed during ingest; retry the scan"
        );
        let mut doi = d.doi.clone();
        let mut doi_norm = doi.as_deref().map(text::normalize_doi);
        if let Some(n) = &doi_norm {
            if doi_owner.get(n).is_some_and(|owner| owner != &work_id) {
                report.problems.push(format!(
                    "{work_id}: DOI {n} is already owned by {}; not overwriting",
                    doi_owner[n]
                ));
                doi = None;
                doi_norm = None;
            }
        }
        let mut arxiv = d.arxiv.clone();
        let mut arxiv_norm = arxiv.as_deref().map(text::normalize_arxiv);
        if let Some(n) = &arxiv_norm {
            if arxiv_owner.get(n).is_some_and(|owner| owner != &work_id) {
                report.problems.push(format!(
                    "{work_id}: arXiv {n} is already owned by {}; not overwriting",
                    arxiv_owner[n]
                ));
                arxiv = None;
                arxiv_norm = None;
            }
        }

        if !existed {
            tx.execute(
                "INSERT INTO works(
                    work_id, kind, title, title_norm, year, venue, doi, doi_norm,
                    arxiv_id, arxiv_norm, status, origin, created_at, updated_at, curated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'curated', 'local', ?11, ?11, ?11)",
                params![
                    work_id,
                    d.kind.as_str(),
                    d.title,
                    normalize(&d.title),
                    d.year,
                    d.venue,
                    doi,
                    doi_norm,
                    arxiv,
                    arxiv_norm,
                    ts,
                ],
            )?;
        } else {
            tx.execute(
                "UPDATE works SET title=CASE WHEN ?11 THEN title ELSE ?2 END,
                    title_norm=CASE WHEN ?11 THEN title_norm ELSE ?3 END,
                    year=CASE WHEN ?11 THEN year ELSE ?4 END, venue=?5, doi=?6,
                    doi_norm=?7, arxiv_id=?8, arxiv_norm=?9, updated_at=?10
                 WHERE work_id=?1",
                params![
                    work_id,
                    d.title,
                    normalize(&d.title),
                    d.year,
                    d.venue,
                    doi,
                    doi_norm,
                    arxiv,
                    arxiv_norm,
                    ts,
                    manual,
                ],
            )?;
        }
        if let Some(n) = doi_norm {
            doi_owner.insert(n, work_id.clone());
        }
        if let Some(n) = arxiv_norm {
            arxiv_owner.insert(n, work_id.clone());
        }

        if !manual {
            tx.execute("DELETE FROM authors WHERE work_id = ?1", params![work_id])?;
            for (i, author) in d.authors.iter().enumerate() {
                tx.execute(
                    "INSERT INTO authors(work_id, position, name, name_norm) VALUES (?1, ?2, ?3, ?4)",
                    params![work_id, i as i64, author, normalize(author)],
                )?;
            }
        }
        for (alias, kind) in d.all_aliases(&work_id) {
            let alias_norm = normalize(&alias);
            if alias_norm.is_empty() {
                continue;
            }
            tx.execute(
                "INSERT OR IGNORE INTO aliases(work_id, alias, alias_norm, kind)
                 VALUES (?1, ?2, ?3, ?4)",
                params![work_id, alias, alias_norm, kind],
            )?;
        }

        let work_has_md = d.has_role(Role::Md);
        let md_status = d
            .files
            .iter()
            .find(|f| f.role == Role::Md)
            .and_then(|f| f.text_status.clone())
            .unwrap_or_else(|| "available".to_string());
        for f in &d.files {
            let path = f.path.to_string_lossy().to_string();
            let text_status = f.text_status.clone().unwrap_or_else(|| match f.role {
                Role::Pdf if work_has_md => md_status.clone(),
                Role::Pdf => "missing".to_string(),
                Role::Md | Role::Note => "available".to_string(),
            });
            let existing_row: Option<(String, String)> = tx
                .query_row(
                    "SELECT file_id, sha256 FROM files WHERE path = ?1",
                    params![path],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match existing_row {
                Some((file_id, sha)) if sha == f.sha256 => {
                    tx.execute(
                        "UPDATE files SET work_id=?2, role=?3, bytes=?4, text_status=?5,
                            pages=?6, text_quality=?7
                         WHERE file_id=?1",
                        params![
                            file_id,
                            work_id,
                            f.role.as_str(),
                            f.bytes,
                            text_status,
                            f.pages,
                            f.text_quality
                        ],
                    )?;
                }
                Some((file_id, _)) => {
                    tx.execute(
                        "UPDATE files SET work_id=?2, role=?3, sha256=?4, bytes=?5,
                            text_status=?6, pages=?7, text_quality=?8,
                            version=version+1, added_at=?9
                         WHERE file_id=?1",
                        params![
                            file_id,
                            work_id,
                            f.role.as_str(),
                            f.sha256,
                            f.bytes,
                            text_status,
                            f.pages,
                            f.text_quality,
                            ts
                        ],
                    )?;
                }
                None => {
                    tx.execute(
                        "INSERT INTO files(
                            file_id, work_id, role, path, sha256, bytes, text_status,
                            pages, text_quality, version, added_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10)",
                        params![
                            file_id_for_path(&f.path),
                            work_id,
                            f.role.as_str(),
                            path,
                            f.sha256,
                            f.bytes,
                            text_status,
                            f.pages,
                            f.text_quality,
                            ts
                        ],
                    )?;
                }
            }
        }
    }

    record_event(
        &tx,
        "ingest",
        None,
        &serde_json::json!({
            "corpus_root": opts.root,
            "pdf_files": report.pdf_files,
            "md_files": report.md_files,
            "note_files": report.note_files,
            "works": report.works,
            "new_works": report.new_works,
            "new_files": report.new_files,
            "updated_files": report.updated_files,
            "dry_run": false,
        }),
    )?;
    tx.commit()?;
    db::rebuild_fts(&conn)?;
    Ok(report)
}

/// `init` creates the data directory and schema without ingesting anything.
pub fn init(cfg: &Config) -> Result<PathBuf> {
    let conn = open_or_create(&cfg.db_path())?;
    record_event(
        &conn,
        "init",
        None,
        &serde_json::json!({ "schema_version": db::schema_version(&conn)? }),
    )?;
    Ok(cfg.db_path())
}

/// Load a work for `get`.
pub fn get_work(cfg: &Config, work_id: &str) -> Result<Option<crate::model::Work>> {
    let Some(conn) = open_optional_readonly(&cfg.db_path())? else {
        return Ok(None);
    };
    load_work(&conn, work_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surname_is_last_token() {
        assert_eq!(surname("Jie Guo"), Some("guo".into()));
        assert_eq!(surname("Henrik Wann Jensen"), Some("jensen".into()));
        assert_eq!(surname("Dario Seyb"), Some("seyb".into()));
    }

    #[test]
    fn title_overlap_links_obvious_case() {
        let a = text::token_jaccard(
            "Practical Gaussian Process Implicit Surfaces with Sparse Convolutions",
            "Practical Gaussian Process Implicit Surfaces",
        );
        assert!(a > 0.6);
    }
}
