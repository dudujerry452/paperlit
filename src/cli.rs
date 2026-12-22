use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use serde_json::json;

use crate::config::Config;
use crate::error::unavailable;
use crate::groups;
use crate::ingest::{self, IngestOptions};
use crate::maintenance::{self, LinkOptions};
use crate::query::{self, FindOptions};
use crate::read::{self, ReadOptions};
use crate::remote::{self, RemoteOptions};
use crate::schema::SCHEMA_VERSION;
use crate::semantic::{self, SearchOptions};

#[derive(Parser, Debug)]
#[command(
    name = "paperlit",
    version,
    about = "Local-first literature asset manager",
    long_about = None
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Browse papers, search and open attachments in the terminal.
    Tui,
    #[command(hide = true)]
    SourceWorker {
        source: String,
        limit: usize,
        #[arg(long)]
        detail: bool,
        query: String,
    },
    #[command(hide = true)]
    Launch {
        program: std::ffi::OsString,
        args: Vec<std::ffi::OsString>,
    },
    /// Create the data directory and catalog schema.
    Init {
        #[arg(long)]
        json: bool,
    },
    /// Ingest a corpus directory (read-only; SHA-256; idempotent).
    Ingest {
        /// Corpus root (default: $PAPERLIT_ROOT or library/ in the data directory).
        path: Option<PathBuf>,
        /// Parse and report, but do not create or write anything.
        #[arg(long)]
        dry_run: bool,
        /// Skip PDF -> Markdown conversion.
        #[arg(long)]
        no_convert: bool,
        /// Write derived Markdown into <root>/md/ instead of the data dir.
        #[arg(long)]
        write_md: bool,
        #[arg(long)]
        json: bool,
    },
    /// Deterministic local search (DOI/arXiv/alias/filename/FTS/fuzzy).
    Find {
        #[arg(required = true, num_args = 1..)]
        query: Vec<String>,
        /// Include remote-cache and stub works.
        #[arg(long)]
        all: bool,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Read a work's Markdown directly (hot path).
    Read {
        #[arg(required = true, num_args = 1..)]
        query: Vec<String>,
        /// Print only the Markdown path(s), one per line.
        #[arg(long)]
        path: bool,
        /// Read notes instead of full text.
        #[arg(long)]
        note: bool,
        /// Also resolve remote-cache works.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// Resolve a work_id to local paths.
    Get {
        work_id: String,
        #[arg(long)]
        pdf: bool,
        #[arg(long)]
        md: bool,
        #[arg(long)]
        note: bool,
        #[arg(long)]
        json: bool,
    },
    /// Search curated local text: exact/FTS for single tokens, semantic otherwise.
    Search {
        #[arg(required = true, num_args = 1..)]
        query: Vec<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// auto: single token -> exact/FTS, longer queries -> semantic.
        #[arg(long, default_value = "auto", value_parser = ["auto", "semantic", "lexical"])]
        mode: String,
        #[arg(long)]
        model_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Search without writing the catalog, or set the default search sources.
    Remote {
        #[arg(required_unless_present = "default", num_args = 1..)]
        query: Vec<String>,
        /// One strategy, a comma list, or all: keyword, embedding, openalex, biorxiv, pubmed, cnki.
        #[arg(long)]
        source: Option<String>,
        /// Save sources for future searches; keyword restores the original default.
        #[arg(long, value_name = "SOURCES", conflicts_with_all = ["query", "source", "limit"])]
        default: Option<String>,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Explicitly ingest a remote result (remote-cache by default).
    Promote {
        remote_id: String,
        #[arg(long)]
        curate: bool,
        #[arg(long)]
        json: bool,
    },
    /// Explicitly move a remote-cache work into curated.
    Curate {
        work_id: String,
        #[arg(long)]
        json: bool,
    },
    /// 根据已有 PDF 重新生成 MD，保留原件并切换到新版。
    RegenMd {
        work_id: String,
        #[arg(long)]
        json: bool,
    },
    /// 恢复到上个版本，不删除磁盘上的任何文件。
    RestoreMd {
        work_id: String,
        #[arg(long)]
        json: bool,
    },
    /// 为已有文献重新拉取 PDF 并转换 Markdown（不新建文献）。
    FetchPdf {
        work_id: String,
        /// 已有 PDF 时另存新版本并重新拉取。
        #[arg(long)]
        force: bool,
        /// 只走普通 HTTP，不弹出浏览器。
        #[arg(long)]
        no_browser: bool,
        #[arg(long)]
        json: bool,
    },
    #[command(hide = true)]
    FetchPdfWorker {
        work_id: String,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        no_browser: bool,
    },
    /// 重新拉取官方 Markdown pull 附件（远端报告，不新建文献）。
    FetchMd {
        work_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Fetch a remote paper's PDF + Markdown into a plain directory (no catalog write).
    Grab {
        /// Remote id: source:id, DOI, arXiv id, OpenAlex W…, or PMID.
        remote_id: String,
        /// Destination root (default: $PAPERLIT_GRAB_DIR or /tmp/paperlit-grab).
        #[arg(long)]
        dest: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Manage paper groups (name + description, no retrieval effect).
    Group {
        #[command(subcommand)]
        command: GroupCommand,
    },
    /// Check missing text, orphans, duplicate hashes, alias conflicts.
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Report catalog counts and coverage.
    Stats {
        #[arg(long)]
        json: bool,
    },
    /// Rebuild exact/FTS and/or semantic indexes.
    Reindex {
        #[arg(long)]
        semantic: bool,
        #[arg(long)]
        exact: bool,
        #[arg(long)]
        model_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Attach metadata or a file to an existing work.
    Link {
        work_id: String,
        /// Correct/replace the displayed title (old title kept as an alias).
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        doi: Option<String>,
        #[arg(long)]
        arxiv: Option<String>,
        #[arg(long = "alias")]
        aliases: Vec<String>,
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Model management.
    Model {
        #[command(subcommand)]
        command: ModelCommand,
    },
    /// Show model directory, dimensions, license, and SHA-256.
    ModelInfo {
        #[arg(long)]
        model_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Print version and schema version.
    Version {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum GroupCommand {
    /// Create a group with a name and description.
    Add {
        name: String,
        #[arg(long)]
        description: String,
        #[arg(long)]
        json: bool,
    },
    /// List groups with member counts.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Show a group's description and member works.
    Show {
        name: String,
        #[arg(long)]
        json: bool,
    },
    /// Delete a group (works are kept).
    Rm {
        name: String,
        #[arg(long)]
        json: bool,
    },
    /// Add an existing work to a group.
    AddWork {
        name: String,
        work_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Remove a work from a group.
    RemoveWork {
        name: String,
        work_id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum ModelCommand {
    Fetch {
        #[arg(long)]
        dest: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    Info {
        #[arg(long)]
        model_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

pub fn run(cli: Cli) -> Result<()> {
    let cfg = Config::from_env()?;
    match cli.command {
        Command::Tui => crate::tui::run(cfg)?,
        Command::SourceWorker {
            source,
            limit,
            detail,
            query,
        } => {
            remote::source_worker(&source, &query, limit, detail)?;
        }
        Command::Launch { program, args } => crate::tui::launch(program, args)?,
        Command::FetchPdfWorker {
            work_id,
            force,
            no_browser,
        } => {
            remote::fetch_pdf_worker(&cfg, &work_id, force, no_browser)?;
        }
        Command::FetchPdf {
            work_id,
            force,
            no_browser,
            json,
        } => match remote::refetch_pdf(&cfg, &work_id, force, !no_browser) {
            Ok(report) => {
                if json {
                    println!("{}", serde_json::to_string_pretty(&report)?);
                } else {
                    println!("PDF 已拉取 · {} · {}", work_id, report.pdf.display());
                    if let Some(md) = &report.md {
                        println!("Markdown: {}", md.display());
                    }
                    for warning in &report.warnings {
                        eprintln!("warning: {warning}");
                    }
                    if report.can_restore {
                        println!("恢复：paperlit restore-md {work_id}");
                    }
                }
            }
            Err(err) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "ok": false,
                            "work_id": work_id,
                            "code": remote::reason_of(&err),
                            "message": format!("{err:#}"),
                        }))?
                    );
                }
                return Err(err);
            }
        },
        Command::FetchMd { work_id, json } => {
            let work = remote::refetch_markdown_pull(&cfg, &work_id)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&work)?);
            } else {
                let path = work
                    .files
                    .iter()
                    .find(|f| f.role == "remote-report")
                    .map(|f| f.path.display().to_string())
                    .unwrap_or_else(|| "(none)".into());
                println!("Markdown pull 已重新拉取 · {} · {}", work.work_id, path);
            }
        }
        Command::Init { json } => {
            let path = ingest::init(&cfg)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "initialized": path,
                        "schema_version": SCHEMA_VERSION,
                    }))?
                );
            } else {
                println!("initialized paperlit catalog: {}", path.display());
                println!("schema version: {SCHEMA_VERSION}");
            }
        }
        Command::Ingest {
            path,
            dry_run,
            no_convert,
            write_md,
            json,
        } => {
            let opts = IngestOptions {
                root: path.unwrap_or_else(|| cfg.corpus_root.clone()),
                dry_run,
                convert: !no_convert || write_md,
                write_md,
            };
            let report = ingest::ingest(&cfg, &opts)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{}", report.human());
            }
        }
        Command::Find {
            query,
            all,
            limit,
            json,
        } => {
            let q = query.join(" ");
            let hits = query::find(&cfg, &q, &FindOptions { all, limit })?;
            if hits.is_empty() {
                return Err(crate::error::not_found(format!(
                    "no local work matches {q:?}"
                )));
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&hits)?);
            } else {
                if let Some(cov) = hits.first().and_then(|h| h.coverage) {
                    println!("coverage: {:.1}%", cov * 100.0);
                }
                for hit in &hits {
                    println!(
                        "{} {}  {}  (score {:.2}, {})",
                        hit.label(),
                        hit.work_id,
                        hit.title,
                        hit.score,
                        hit.match_reason
                    );
                    for path in &hit.paths {
                        println!("    {}", path.display());
                    }
                }
            }
        }
        Command::Read {
            query,
            path,
            note,
            all,
            json,
        } => {
            let q = query.join(" ");
            let result = read::read(
                &cfg,
                &q,
                &ReadOptions {
                    path_only: path,
                    note,
                    all,
                },
            )?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "work_id": result.work.work_id,
                        "title": result.work.title,
                        "status": result.work.status,
                        "origin": result.work.origin,
                        "source": result.work.source(),
                        "role": result.role,
                        "path": result.path,
                        "paths": result.paths,
                        "text": result.text,
                    }))?
                );
            } else if path {
                let mut out = String::new();
                for p in &result.paths {
                    out.push_str(&p.display().to_string());
                    out.push('\n');
                }
                write_stdout(out.as_bytes())?;
            } else {
                eprintln!(
                    "{} {}  {}",
                    result.work.label(),
                    result.work.work_id,
                    result.work.title
                );
                eprintln!("path: {}", result.path.display());
                write_stdout(result.text.as_bytes())?;
                if !result.text.ends_with('\n') {
                    write_stdout(b"\n")?;
                }
            }
        }
        Command::Get {
            work_id,
            pdf,
            md,
            note,
            json,
        } => {
            let work = ingest::get_work(&cfg, &work_id)?
                .ok_or_else(|| crate::error::not_found(format!("work {work_id} not found")))?;
            let role = match (pdf, md, note) {
                (true, false, false) => Some("pdf"),
                (false, true, false) => Some("md"),
                (false, false, true) => Some("note"),
                (false, false, false) => None,
                _ => {
                    return Err(anyhow::Error::new(crate::error::ExitCodeErr::usage(
                        "choose at most one of --pdf/--md/--note",
                    )))
                }
            };
            let paths = query::get_paths(&work, role);
            if let Some(role) = role {
                if paths.is_empty() {
                    return Err(crate::error::not_found(format!(
                        "work {work_id} has no {role} attachment"
                    )));
                }
            }
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "work": work,
                        "paths": paths,
                    }))?
                );
            } else {
                println!("{} {}  {}", work.label(), work.work_id, work.title);
                if !work.authors.is_empty() {
                    println!("  authors: {}", work.authors.join(", "));
                }
                if let Some(year) = work.year {
                    println!("  year: {year}");
                }
                if let Some(doi) = &work.doi {
                    println!("  doi: {doi}");
                }
                if let Some(arxiv) = &work.arxiv_id {
                    println!("  arxiv: {arxiv}");
                }
                for f in &work.files {
                    println!(
                        "  {:<5} {}  ({}, {})",
                        f.role,
                        f.path.display(),
                        f.text_status,
                        &f.sha256[..12.min(f.sha256.len())]
                    );
                }
            }
        }
        Command::RegenMd { work_id, json } => {
            change_md(&cfg, &work_id, crate::versions::Change::Regenerate, json)?
        }
        Command::RestoreMd { work_id, json } => {
            change_md(&cfg, &work_id, crate::versions::Change::Restore, json)?
        }
        Command::Doctor { json } => {
            let report = maintenance::doctor(&cfg)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{}", report.human());
            }
        }
        Command::Stats { json } => {
            let report = maintenance::stats(&cfg)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{}", report.human());
            }
        }
        Command::Reindex {
            semantic,
            exact,
            model_dir,
            json,
        } => {
            let mut rebuilt: Vec<&str> = Vec::new();
            let mut semantic_stats = None;
            if semantic {
                let stats = semantic::reindex(&cfg, model_dir.as_deref())?;
                if json {
                    semantic_stats = Some(stats);
                } else {
                    println!(
                        "rebuilt semantic index: {} works, {} files, {} chunks, coverage {:.1}% ({} ms)",
                        stats.works_indexed,
                        stats.files_indexed,
                        stats.chunks,
                        stats.coverage * 100.0,
                        stats.elapsed_ms
                    );
                }
                rebuilt.push("semantic");
            }
            if exact || !semantic {
                query::reindex_exact(&cfg)?;
                if !json {
                    println!("rebuilt exact/FTS index");
                }
                rebuilt.push("exact");
            }
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "reindexed": rebuilt,
                        "semantic": semantic_stats,
                    }))?
                );
            }
        }
        Command::Link {
            work_id,
            title,
            doi,
            arxiv,
            aliases,
            file,
            json,
        } => {
            let work = maintenance::link(
                &cfg,
                &work_id,
                &LinkOptions {
                    title,
                    doi,
                    arxiv,
                    aliases,
                    file,
                },
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&work)?);
            } else {
                println!("linked {}: {}", work.work_id, work.title);
                if let Some(doi) = &work.doi {
                    println!("  doi: {doi}");
                }
                if let Some(arxiv) = &work.arxiv_id {
                    println!("  arxiv: {arxiv}");
                }
                for a in &work.aliases {
                    println!("  alias[{}]: {}", a.kind, a.alias);
                }
            }
        }
        Command::Version { json } => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "name": "paperlit",
                        "version": env!("CARGO_PKG_VERSION"),
                        "schema_version": SCHEMA_VERSION,
                    }))?
                );
            } else {
                println!(
                    "paperlit {} (schema {})",
                    env!("CARGO_PKG_VERSION"),
                    SCHEMA_VERSION
                );
            }
        }
        Command::Search {
            query,
            limit,
            mode,
            model_dir,
            json,
        } => {
            let q = query.join(" ");
            let lexical = mode == "lexical"
                || (mode == "auto"
                    && q.split_whitespace().count() <= 1
                    && !crate::text::has_cjk(&q));
            let hits = if lexical {
                query::find(&cfg, &q, &FindOptions { all: false, limit })?
            } else {
                semantic::search(&cfg, &q, &SearchOptions { limit, model_dir })?
            };
            if hits.is_empty() {
                let kind = if lexical { "lexical" } else { "semantic" };
                return Err(crate::error::not_found(format!(
                    "no {kind} match for {q:?}"
                )));
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&hits)?);
            } else {
                if lexical {
                    eprintln!("mode: lexical (FTS; use --mode semantic to force embeddings)");
                } else if let Some(cov) = hits.first().and_then(|h| h.coverage) {
                    println!("coverage: {:.1}%", cov * 100.0);
                }
                for hit in &hits {
                    println!(
                        "{} {}  {}  (score {:.2}, {})",
                        hit.label(),
                        hit.work_id,
                        hit.title,
                        hit.score,
                        hit.match_reason
                    );
                    if let Some(snippet) = &hit.snippet {
                        println!("    {snippet}");
                    }
                    for path in &hit.paths {
                        println!("    {}", path.display());
                    }
                }
            }
        }
        Command::Remote {
            query,
            source,
            default,
            limit,
            json,
        } => {
            if let Some(raw) = default {
                let spec = remote::canonical_source(&raw)?;
                crate::config::save_remote_source(&spec)?;
                if json {
                    println!("{}", json!({"remote_source": spec}));
                } else {
                    println!("remote_source = {spec}");
                }
                return Ok(());
            }
            let strategy = match &source {
                Some(s) => s.clone(),
                None => crate::config::remote_source()?,
            };
            let q = query.join(" ");
            let results = remote::remote(
                &q,
                &RemoteOptions {
                    strategy,
                    limit,
                    source,
                },
            )?;
            if results.is_empty() {
                return Err(crate::error::not_found(format!(
                    "no remote results for {q:?}"
                )));
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&results)?);
            } else {
                for r in &results {
                    println!(
                        "{} {}  {}  ({})",
                        r.label,
                        r.id,
                        r.title,
                        r.published.as_deref().unwrap_or("n.d.")
                    );
                    if r.matched_sources.len() > 1 {
                        println!("    matches: {}", r.match_labels());
                    }
                    if let Some(doi) = &r.doi {
                        println!("    doi: {doi}");
                    }
                    if let Some(arxiv) = &r.arxiv_id {
                        println!("    arxiv: {arxiv}");
                    }
                    if let Some(abstract_text) = &r.abstract_text {
                        println!("    {}", truncate(abstract_text, 360));
                    }
                    if let Some(url) = &r.url {
                        println!("    {url}");
                    }
                }
            }
        }
        Command::Promote {
            remote_id,
            curate,
            json,
        } => {
            let work = remote::promote(&cfg, &remote_id, curate)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&work)?);
            } else {
                println!("{} {}  {}", work.label(), work.work_id, work.title);
                println!("  origin: {}", work.origin);
                println!("  status: {}", work.status);
                for f in &work.files {
                    println!("  {:<13} {}", f.role, f.path.display());
                }
            }
        }
        Command::Curate { work_id, json } => {
            let work = remote::curate(&cfg, &work_id)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&work)?);
            } else {
                println!("{} {}  {}", work.label(), work.work_id, work.title);
                println!("  origin: {}", work.origin);
                println!("  status: {}", work.status);
            }
        }
        Command::Grab {
            remote_id,
            dest,
            json,
        } => {
            let grabbed = remote::grab(&remote_id, dest.as_deref())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&grabbed)?);
            } else {
                println!(
                    "{} {}  {}  (未入库)",
                    grabbed.label, grabbed.id, grabbed.title
                );
                if let Some(year) = grabbed.year {
                    println!("  year: {year}");
                }
                println!("  dir: {}", grabbed.dir.display());
                match &grabbed.pdf {
                    Some(path) => println!("  pdf: {}", path.display()),
                    None => println!("  pdf: none"),
                }
                match &grabbed.md {
                    Some(path) => println!("  md:  {}", path.display()),
                    None => println!("  md:  none (abstract only)"),
                }
                println!("  report: {}", grabbed.report.display());
                if let Some(quality) = &grabbed.text_quality {
                    println!("  text_quality: {quality}");
                }
                println!("  note: grab 只写目录，不写入 catalog；要入库用 promote/curate");
            }
        }
        Command::Group { command } => match command {
            GroupCommand::Add {
                name,
                description,
                json,
            } => {
                let group = groups::add(&cfg, &name, &description)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&group)?);
                } else {
                    println!("{}  {}  (0 works)", group.group_id, group.name);
                    println!("  {}", group.description);
                }
            }
            GroupCommand::List { json } => {
                let all = groups::list(&cfg)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&all)?);
                } else if all.is_empty() {
                    println!("no groups");
                } else {
                    print!("{}", groups::render_list(&all));
                }
            }
            GroupCommand::Show { name, json } => {
                let detail = groups::show(&cfg, &name)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&detail)?);
                } else {
                    println!("{}  {}", detail.group_id, detail.name);
                    println!("  {}", detail.description);
                    if detail.works.is_empty() {
                        println!("  (no works)");
                    }
                    for w in &detail.works {
                        println!("  {}  {}  [{}]", w.work_id, w.title, w.status);
                    }
                }
            }
            GroupCommand::Rm { name, json } => {
                let group = groups::remove(&cfg, &name)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&group)?);
                } else {
                    println!(
                        "removed {} {}  ({} memberships)",
                        group.group_id, group.name, group.work_count
                    );
                }
            }
            GroupCommand::AddWork {
                name,
                work_id,
                json,
            } => {
                let membership = groups::add_work(&cfg, &name, &work_id)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&membership)?);
                } else if membership.changed {
                    println!("added {} to {}", membership.work_id, membership.group);
                } else {
                    println!("{} is already in {}", membership.work_id, membership.group);
                }
            }
            GroupCommand::RemoveWork {
                name,
                work_id,
                json,
            } => {
                let membership = groups::remove_work(&cfg, &name, &work_id)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&membership)?);
                } else if membership.changed {
                    println!("removed {} from {}", membership.work_id, membership.group);
                } else {
                    println!("{} is not in {}", membership.work_id, membership.group);
                }
            }
        },
        Command::ModelInfo { model_dir, json } => {
            print_model_info(model_dir.as_deref(), json)?;
        }
        Command::Model { command } => match command {
            ModelCommand::Info { model_dir, json } => {
                let info = semantic::model_info(model_dir.as_deref())?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&info)?);
                } else {
                    println!("model: {} {}", info.model_id, info.version);
                    println!("  dir: {}", info.dir.display());
                    println!("  dim: {}  max_tokens: {}", info.dim, info.max_tokens);
                    println!("  license: {}  source: {}", info.license, info.source);
                    if let Some(sha) = &info.model_sha256 {
                        println!("  model sha256: {sha}");
                    }
                    if let Some(sha) = &info.tokenizer_sha256 {
                        println!("  tokenizer sha256: {sha}");
                    }
                    println!(
                        "  onnxruntime: {}",
                        info.ort_dylib
                            .as_deref()
                            .unwrap_or("ORT_DYLIB_PATH not set")
                    );
                    println!("  ok: {}", info.ok);
                    for p in &info.problems {
                        println!("  problem: {p}");
                    }
                }
            }
            ModelCommand::Fetch { .. } => {
                return Err(unavailable(
                    "`model fetch` downloads from the network and is deferred to M6;                      use the shared model dir or PAPERLIT_MODEL_DIR",
                ));
            }
        },
    }
    Ok(())
}

fn change_md(cfg: &Config, id: &str, action: crate::versions::Change, json: bool) -> Result<()> {
    let result = crate::versions::change(cfg, id, action)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        let label = if action == crate::versions::Change::Restore {
            "已恢复上个版本"
        } else {
            "已根据 PDF 重新生成 MD"
        };
        println!(
            "{} · {} · {}",
            id,
            label,
            result
                .current
                .as_deref()
                .map_or_else(|| "原先无 MD".into(), |p| p.display().to_string())
        );
        if result.can_restore {
            println!("恢复：paperlit restore-md {id}");
        }
    }
    Ok(())
}

fn write_stdout(bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    match std::io::stdout().write_all(bytes) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for c in s.chars().take(max_chars) {
        out.push(c);
    }
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn print_model_info(model_dir: Option<&std::path::Path>, json: bool) -> Result<()> {
    let info = semantic::model_info(model_dir)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&info)?);
    } else {
        println!("model: {} {}", info.model_id, info.version);
        println!("  dir: {}", info.dir.display());
        println!("  dim: {}  max_tokens: {}", info.dim, info.max_tokens);
        println!("  license: {}  source: {}", info.license, info.source);
        if let Some(sha) = &info.model_sha256 {
            println!("  model sha256: {sha}");
        }
        if let Some(sha) = &info.tokenizer_sha256 {
            println!("  tokenizer sha256: {sha}");
        }
        println!(
            "  onnxruntime: {}",
            info.ort_dylib
                .as_deref()
                .unwrap_or("ORT_DYLIB_PATH not set")
        );
        println!("  ok: {}", info.ok);
        for p in &info.problems {
            println!("  problem: {p}");
        }
    }
    Ok(())
}
