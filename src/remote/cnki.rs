//! CNKI's journal portal publishes HTML, while KNS search needs a browser.
//! Keep both behind the same provider boundary. No cookies cross this boundary.
use std::{
    env,
    path::Path,
    process::{Command, Stdio},
};

use anyhow::{ensure, Context, Result};
use regex::Regex;
use serde::{de::DeserializeOwned, Deserialize};

use super::{is_pdf, scripts_dir, Citation, RemoteResult};
use crate::error::fail;

pub(super) fn journal_id(url: &str) -> Option<String> {
    if !url.starts_with("https://") {
        return None;
    }
    let re = Regex::new(r"(?i)^https://([a-z0-9-]+)\.cbpt\.cnki\.net/portal/journal/portal/+client/paper/([0-9a-f]{32})/?$").unwrap();
    let parts = re.captures(url.split(['?', '#']).next()?)?;
    Some(format!("{}.{}", &parts[1], &parts[2]).to_ascii_lowercase())
}

#[derive(Deserialize)]
struct Record {
    id: String,
    title: String,
    authors: Vec<String>,
    venue: Option<String>,
    published: Option<String>,
    doi: Option<String>,
    #[serde(rename = "abstract")]
    abstract_text: Option<String>,
    url: Option<String>,
    pdf_url: Option<String>,
    #[serde(flatten)]
    citation: Citation,
}

impl Record {
    fn into_result(self) -> Result<RemoteResult> {
        ensure!(
            !self.title.trim().is_empty() && !self.id.is_empty(),
            "CNKI: incomplete record"
        );
        let mut r = RemoteResult::new("cnki", &self.id);
        r.title = self.title;
        r.authors = self.authors;
        r.venue = self.venue;
        r.year = self
            .published
            .as_deref()
            .and_then(|s| s.get(..4)?.parse().ok());
        r.published = self.published;
        r.doi = self.doi;
        r.url = self.url;
        r.pdf_url = self.pdf_url;
        r.abstract_text = self.abstract_text;
        r.citation = self.citation;
        Ok(r)
    }
}

fn run<T: DeserializeOwned>(
    action: &str,
    value: &str,
    arg: impl AsRef<std::ffi::OsStr>,
) -> Result<T> {
    let python = env::var_os("PAPERLIT_CNKI_PYTHON")
        .or_else(|| env::var_os("PAPERLIT_PYTHON"))
        .unwrap_or_else(|| "python3".into());
    let mut cmd = Command::new(python);
    cmd.args(["-c", include_str!("../../scripts/cnki.py"), action, value])
        .arg(arg)
        .stderr(Stdio::inherit());
    if let Some(dir) = scripts_dir() {
        let mut paths = dir.into_os_string();
        if let Some(old) = env::var_os("PYTHONPATH") {
            paths.push(":");
            paths.push(old);
        }
        cmd.env("PYTHONPATH", paths);
    }
    let output = cmd
        .output()
        .context("CNKI: Python missing; use nix develop .#cnki")?;
    if !output.status.success() {
        let code = output
            .status
            .code()
            .filter(|n| (2..=4).contains(n))
            .unwrap_or(5);
        return Err(fail(code, format!("CNKI {action} failed")));
    }
    serde_json::from_slice(&output.stdout).context("CNKI: invalid helper response")
}

pub(super) fn search(query: &str, limit: usize) -> Result<Vec<RemoteResult>> {
    let rows: Vec<Record> = run("search", query, limit.to_string())?;
    rows.into_iter()
        .take(limit)
        .map(Record::into_result)
        .collect()
}

pub(super) fn detail(id: &str) -> Result<RemoteResult> {
    let record: Record = run("detail", id, "")?;
    ensure!(record.id == id, "CNKI returned a different identifier");
    record.into_result()
}

pub(super) fn download(result: &RemoteResult, target: &Path) -> Result<()> {
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let request = serde_json::json!({"id": result.id, "title": result.title});
    run::<bool>("download", &request.to_string(), target)?;
    ensure!(is_pdf(target), "CNKI: not a PDF");
    Ok(())
}

// Early-online metadata often lacks issue/pages. Only supplement missing fields.
pub(super) fn supplement(r: &mut RemoteResult, pdf: Option<&Path>) {
    let Some(pdf) = pdf else { return };
    if r.source != "cnki" || (r.citation.issue.is_some() && r.citation.pages.is_some()) {
        return;
    }
    match run::<Citation>("citation", r.venue.as_deref().unwrap_or_default(), pdf) {
        Ok(c) => {
            r.citation.issue = r.citation.issue.take().or(c.issue);
            r.citation.pages = r.citation.pages.take().or(c.pages);
        }
        Err(err) => eprintln!("warning: CNKI citation supplement skipped: {err}"),
    }
}
