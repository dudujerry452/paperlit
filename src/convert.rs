//! PDF -> Markdown via the local PDFium / MarkItDown helper.
//!
//! The helper is resolved from `PAPERLIT_PDF2MD` (Nix wrapper / tests) or from
//! the repository's `scripts/pdf2md.py`.  Conversion writes an atomically
//! created file and never overwrites an existing Markdown file.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use anyhow::{Context, Result};
use regex::Regex;

use crate::metadata::sha256_file;

#[derive(Debug, Clone)]
pub struct ConvertedText {
    pub path: PathBuf,
    pub sha256: String,
    pub bytes: i64,
    pub pages: Option<i64>,
    pub text_status: String,
    pub text_quality: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ConvertOptions {
    pub write_md: bool,
    pub data_dir: PathBuf,
    pub corpus_root: PathBuf,
}

pub fn target_path(opts: &ConvertOptions, work_id: &str, pdf: &Path) -> PathBuf {
    let stem = pdf
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("document");
    if opts.write_md {
        opts.corpus_root.join("md").join(format!("{stem}.md"))
    } else {
        opts.data_dir
            .join("text")
            .join(work_id)
            .join(format!("{stem}.md"))
    }
}

/// Convert `pdf` to `target`.  Returns Err if the helper is missing or fails;
/// never leaves a partial target behind.
pub fn convert_pdf(pdf: &Path, target: &Path) -> Result<ConvertedText> {
    if target.exists() {
        anyhow::bail!("target {} already exists", target.display());
    }
    let (program, script) = helper()?;
    let mut cmd = Command::new(&program);
    if !script.as_os_str().is_empty() {
        cmd.arg(&script);
    }
    let parent = target.parent().context("missing output directory")?;
    fs::create_dir_all(parent)?;
    let assets = tempfile::Builder::new()
        .prefix("figures-")
        .tempdir_in(parent)?;
    let output = cmd
        .env("PAPERLIT_PDF_ASSETS", assets.path())
        .arg(pdf)
        .output()
        .with_context(|| format!("running {} {}", program.display(), script.display()))?;
    if !output.status.success() {
        anyhow::bail!(
            "helper failed for {}: {}",
            pdf.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    write_atomic(target, text.as_bytes())?;
    if text.contains(&format!(
        "]({}/",
        assets.path().file_name().unwrap().to_string_lossy()
    )) {
        let _ = assets.keep();
    }
    let (sha256, bytes) = sha256_file(target)?;
    let pages = count_pages(&text);
    let (text_status, text_quality) = assess_quality(&text, pages);
    Ok(ConvertedText {
        path: target.to_path_buf(),
        sha256,
        bytes,
        pages,
        text_status,
        text_quality,
    })
}

fn helper() -> Result<(PathBuf, PathBuf)> {
    if let Some(pdf2md) = std::env::var_os("PAPERLIT_PDF2MD") {
        let script = PathBuf::from(pdf2md);
        if !script.exists() {
            anyhow::bail!(
                "PAPERLIT_PDF2MD points to {}, which does not exist",
                script.display()
            );
        }
        let python = std::env::var_os("PAPERLIT_PYTHON")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("python3"));
        if script.extension().and_then(|e| e.to_str()) == Some("py") {
            return Ok((python, script));
        }
        return Ok((script, PathBuf::new()));
    }

    let script = find_repo_script().context(
        "PDF conversion helper not found; set PAPERLIT_PDF2MD to scripts/pdf2md.py \
         (the Nix dev shell does this)",
    )?;
    let python = std::env::var_os("PAPERLIT_PYTHON")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("python3"));
    Ok((python, script))
}

fn find_repo_script() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // Release: <prefix>/bin/paperlit. Development: <repo>/target/[triple/]profile/.
    // Do not compile the build user's absolute CARGO_MANIFEST_DIR into a release.
    let prefix = exe.parent()?.parent()?;
    let bundled = prefix.join("share/paperlit/scripts/pdf2md.py");
    if bundled.is_file() {
        return Some(bundled);
    }
    let target = prefix
        .ancestors()
        .take(3)
        .find(|dir| dir.ends_with("target"))?;
    let script = target.parent()?.join("scripts/pdf2md.py");
    script.is_file().then_some(script)
}

pub fn write_atomic(target: &Path, data: &[u8]) -> Result<()> {
    let pid = std::process::id();
    let tmp = target.with_extension(format!("md.tmp-{pid}"));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .with_context(|| format!("creating {}", tmp.display()))?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    // Hard-link creates the final name atomically and refuses to overwrite.
    match fs::hard_link(&tmp, target) {
        Ok(()) => {
            let _ = fs::remove_file(&tmp);
            Ok(())
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err).with_context(|| format!("creating {}", target.display()))
        }
    }
}

pub fn count_pages(text: &str) -> Option<i64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?m)^## Page ([0-9]+)\s*$").expect("page regex"));
    re.captures_iter(text)
        .filter_map(|c| c.get(1)?.as_str().parse::<i64>().ok())
        .max()
}

/// Scanned/complex PDFs produce almost no text.  v1 has no OCR, so mark them
/// `low_quality` instead of pretending the text is usable.
pub fn assess_quality(text: &str, pages: Option<i64>) -> (String, Option<String>) {
    let body = strip_page_markers(text);
    // Repeated publisher footers alone must not make a broken extraction usable.
    let mut seen = std::collections::HashSet::new();
    let chars = body
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("![") && !line.starts_with("> 公式待核对"))
        .filter(|line| pages.unwrap_or(0) < 3 || seen.insert(*line))
        .map(|line| {
            line.chars()
                .filter(|c| !c.is_whitespace() && !c.is_control())
                .count() as i64
        })
        .sum::<i64>();
    let chars_per_page = match pages {
        Some(p) if p > 0 => chars / p,
        _ => chars,
    };
    if chars < 200 || (pages.is_some() && chars_per_page < 80) {
        (
            "low_quality".into(),
            Some(format!("{chars} non-space chars, {chars_per_page}/page")),
        )
    } else {
        ("available".into(), None)
    }
}

/// Strip `## Page N` marker lines from a chunk for embedding/snippets.
pub fn strip_page_markers(text: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    static BLANKS: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?m)^## Page [0-9]+\s*$").expect("page regex"));
    let stripped = re.replace_all(text, "");
    let blanks = BLANKS.get_or_init(|| Regex::new(r"\n{3,}").expect("blank regex"));
    blanks.replace_all(stripped.trim(), "\n\n").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_pages_and_quality() {
        let text = "## Page 1\n\nhello world\n\n## Page 2\n\nmore text";
        assert_eq!(count_pages(text), Some(2));
        let (status, _) = assess_quality(text, Some(2));
        assert_eq!(status, "low_quality");
        let long = "word ".repeat(2000);
        let (status, _) = assess_quality(&long, Some(2));
        assert_eq!(status, "available");
    }

    #[test]
    fn repeated_footer_is_not_body_text() {
        let text = (1..=10)
            .map(|n| format!("## Page {n}\n\n{}\n", "Publisher footer ".repeat(9)))
            .collect::<String>();
        assert_eq!(assess_quality(&text, count_pages(&text)).0, "low_quality");
    }

    #[test]
    fn strips_markers() {
        assert_eq!(
            strip_page_markers("## Page 1\n\nA\n\n## Page 2\n\nB"),
            "A\n\nB"
        );
    }
}
