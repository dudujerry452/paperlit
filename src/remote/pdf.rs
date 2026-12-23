//! Generic PDF retrieval + optional stealth-browser fallback. Provider adapters
//! choose candidate URLs; browser details stay behind the shared Python helper.
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use rustix::{
    event::{poll, PollFd, PollFlags, Timespec},
    process::{kill_process_group, setsid, Signal},
};
use serde::{Deserialize, Serialize};

use super::{
    fetch_paper, fetch_pdf_to_with, is_pdf, load_work, now, pdf_target, resolve_pdf_urls,
    scripts_dir, RemoteResult,
};
use crate::{
    config::Config,
    convert,
    error::{exit_code, fail, fail_pdf, ExitCodeErr},
    metadata::sha256_file,
    versions,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfFailure {
    pub code: String,
    pub message: String,
    pub at: i64,
}

impl PdfFailure {
    pub fn label(&self) -> String {
        match self.code.as_str() {
            "no-pdf" => "无开放 PDF".into(),
            "challenge" => "需要人机验证".into(),
            "challenge-loop" => "验证循环（检查浏览器或代理）".into(),
            "login" => "需要登录或无下载权限".into(),
            "non-pdf" => "返回内容不是 PDF".into(),
            "network" => "网络失败".into(),
            "browser-unavailable" => "浏览器不可用".into(),
            "chrome-unconfigured" => "未配置 Chrome 路径（按 5 设置）".into(),
            "chrome-missing" => "Chrome 路径无效（按 5 设置）".into(),
            "timeout" => "等待验证超时".into(),
            "cancelled" => "已取消拉取".into(),
            "conversion" => "Markdown 转换失败".into(),
            _ => "下载失败".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfFetchReport {
    pub work_id: String,
    pub pdf: PathBuf,
    pub md: Option<PathBuf>,
    pub previous: Option<PathBuf>,
    pub current: Option<PathBuf>,
    pub can_restore: bool,
    pub warnings: Vec<String>,
}

pub(crate) fn pdf_failure(conn: &Connection, work_id: &str) -> Result<Option<PdfFailure>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key=?1",
            [format!("pdf-status:{work_id}")],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
}

pub fn reason_of(err: &anyhow::Error) -> String {
    err.downcast_ref::<ExitCodeErr>()
        .and_then(|e| e.reason.clone())
        .unwrap_or_else(|| "network".into())
}

pub(super) fn save_failure(conn: &Connection, work_id: &str, err: &anyhow::Error) -> Result<()> {
    let value = PdfFailure {
        code: reason_of(err),
        message: format!("{err:#}"),
        at: now(),
    };
    conn.execute(
        "INSERT OR REPLACE INTO meta(key,value) VALUES(?1,?2)",
        params![
            format!("pdf-status:{work_id}"),
            serde_json::to_string(&value)?
        ],
    )?;
    Ok(())
}

pub(super) fn store_failure(conn: &Connection, work_id: &str, err: &anyhow::Error) -> Result<()> {
    save_failure(conn, work_id, err)
}

pub(crate) fn record_pdf_failure(cfg: &Config, work_id: &str, err: &anyhow::Error) {
    if let Ok(Some(conn)) = crate::db::open_optional_rw_migrated(&cfg.db_path()) {
        if let Err(save_err) = save_failure(&conn, work_id, err) {
            eprintln!("warning: could not record PDF failure: {save_err}");
        }
    }
}

pub(crate) fn clear_pdf_failure(conn: &Connection, work_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM meta WHERE key=?1",
        [format!("pdf-status:{work_id}")],
    )?;
    Ok(())
}

pub(super) fn browser_allowed(requested: bool) -> Result<bool> {
    if !requested || std::env::var("PAPERLIT_NO_BROWSER").ok().as_deref() == Some("1") {
        return Ok(false);
    }
    crate::config::allow_browser()
}

fn browser_python() -> std::ffi::OsString {
    std::env::var_os("PAPERLIT_BROWSER_PYTHON")
        .or_else(|| std::env::var_os("PAPERLIT_PYTHON"))
        .or_else(|| std::env::var_os("PAPERLIT_CNKI_PYTHON"))
        .unwrap_or_else(|| "python3".into())
}

fn browser_fetch(source: &str, id: &str, urls: &[String], target: &Path) -> Result<()> {
    let chrome_path = crate::config::chrome_path()?;
    let Some(chrome_path) = chrome_path else {
        return Err(fail_pdf(
            "chrome-unconfigured",
            "未设置 Chrome 路径，请按 5 打开设置页配置 Chrome 路径（或在用户 settings.toml 设置 chrome_path）",
        ));
    };
    if let Err(reason) = crate::config::validate_chrome_path(&chrome_path) {
        return Err(fail_pdf(
            "chrome-missing",
            format!(
                "Chrome 路径无效（{reason}）：{}；请按 5 打开设置页检查 Chrome 路径",
                chrome_path.display()
            ),
        ));
    }
    let timeout = crate::config::browser_timeout()?;
    let script = std::env::var_os("PAPERLIT_BROWSER_SCRIPT")
        .map(PathBuf::from)
        .or_else(|| scripts_dir().map(|dir| dir.join("pdf_fetch.py")))
        .context("找不到 PDF 浏览器适配器脚本")?;
    if !script.is_file() {
        return Err(fail_pdf(
            "browser-unavailable",
            format!("PDF 浏览器适配器脚本不存在：{}", script.display()),
        ));
    }
    let python = browser_python();
    let request = serde_json::json!({
        "source": source,
        "id": id,
        "urls": urls,
        "target": target,
        "chrome_path": chrome_path,
        "timeout": timeout,
    });
    let output = Command::new(&python)
        .arg(&script)
        .arg(request.to_string())
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|err| {
            fail_pdf(
                "browser-unavailable",
                format!("无法启动 PDF 浏览器适配器：{err}"),
            )
        })?;
    if output.status.success() && is_pdf(target) {
        return Ok(());
    }
    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).unwrap_or(serde_json::Value::Null);
    let code = value["code"].as_str().unwrap_or("browser-unavailable");
    let message = value["message"]
        .as_str()
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            let text = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if text.is_empty() {
                "浏览器下载失败".into()
            } else {
                text
            }
        });
    Err(fail_pdf(code, message))
}

/// Download a PDF using normal HTTP first, then the shared stealth browser if
/// allowed. Both paths are adapter-agnostic and leave old files untouched.
pub(super) fn fetch_pdf_hybrid(
    source: &str,
    id: &str,
    result: &RemoteResult,
    target: &Path,
    allow_browser: bool,
) -> Result<PathBuf> {
    let urls = resolve_pdf_urls(source, id, result)?;
    if source == "cnki" {
        return fetch_pdf_to_with(source, id, result, target)?.context("CNKI 未返回 PDF");
    }
    if urls.is_empty() {
        return Err(fail_pdf("no-pdf", "没有可用的开放获取 PDF 链接"));
    }
    match fetch_pdf_to_with(source, id, result, target) {
        Ok(Some(path)) => Ok(path),
        Ok(None) => Err(fail_pdf("no-pdf", "没有可用的开放获取 PDF 链接")),
        Err(http_err) => {
            if browser_allowed(allow_browser)? {
                match browser_fetch(source, id, &urls, target) {
                    Ok(()) => Ok(target.to_path_buf()),
                    Err(browser_err) => Err(anyhow::Error::new(
                        ExitCodeErr::new(exit_code(&browser_err), format!("{browser_err:#}"))
                            .with_reason(reason_of(&browser_err)),
                    )),
                }
            } else {
                Err(http_err)
            }
        }
    }
}

fn next_pdf_target(cfg: &Config, source: &str, id: &str, used: &[PathBuf]) -> PathBuf {
    let base = pdf_target(cfg, source, id);
    if !base.exists() && !used.contains(&base) {
        return base;
    }
    let stem = base.file_stem().and_then(|s| s.to_str()).unwrap_or("paper");
    for n in 2..10_000 {
        let candidate = base.with_file_name(format!("{stem}v{n}.pdf"));
        if !candidate.exists() && !used.contains(&candidate) {
            return candidate;
        }
    }
    base.with_file_name(format!("{stem}-new.pdf"))
}

/// Explicitly fetch/re-fetch a work's PDF without creating a new work.
pub fn refetch_pdf(
    cfg: &Config,
    work_id: &str,
    force: bool,
    allow_browser: bool,
) -> Result<PdfFetchReport> {
    let conn = crate::db::open_optional_rw_migrated(&cfg.db_path())?
        .ok_or_else(|| crate::error::unavailable("文献库未初始化"))?;
    let work = load_work(&conn, work_id)?
        .ok_or_else(|| crate::error::not_found(format!("没有文献 {work_id}")))?;
    if work.status == "archived" {
        return Err(fail(1, format!("work {work_id} is archived")));
    }
    if work.status != "curated" && work.status != "remote-cache" {
        return Err(fail(1, "仅支持本地文献和已缓存文献"));
    }
    let existing_pdfs: Vec<_> = work
        .files
        .iter()
        .filter(|f| f.role == "pdf")
        .cloned()
        .collect();
    if !existing_pdfs.is_empty() && !force {
        return Err(fail(
            1,
            "已有 PDF · 如需重新拉取请加 --force 或 TUI 按 P 后确认",
        ));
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
        .ok_or_else(|| fail(2, "该文献没有远端来源，无法重新拉取 PDF"))?;
    if source == "local" {
        return Err(fail(2, "该文献没有远端来源，无法重新拉取 PDF"));
    }
    let result = match fetch_paper(&source, &remote_id) {
        Ok(result) => result,
        Err(err) => {
            record_pdf_failure(cfg, work_id, &err);
            return Err(err);
        }
    };
    let target = if existing_pdfs.is_empty() {
        pdf_target(cfg, &source, &remote_id)
    } else {
        let used: Vec<PathBuf> = work.files.iter().map(|f| f.path.clone()).collect();
        next_pdf_target(cfg, &source, &remote_id, &used)
    };
    let existed = target.exists();
    let pdf = match fetch_pdf_hybrid(&source, &remote_id, &result, &target, allow_browser) {
        Ok(path) => path,
        Err(err) => {
            save_failure(&conn, work_id, &err)?;
            return Err(err);
        }
    };
    if !is_pdf(&pdf) {
        let err = fail_pdf("non-pdf", "下载结果不是有效 PDF");
        save_failure(&conn, work_id, &err)?;
        return Err(err);
    }
    // Re-fetching the same bytes must not create a duplicate PDF version.
    let (new_sha, _) = sha256_file(&pdf)?;
    if let Some(same) = existing_pdfs.iter().find(|f| f.sha256 == new_sha) {
        if !existed {
            let _ = fs::remove_file(&pdf);
        }
        clear_pdf_failure(&conn, work_id)?;
        let work = load_work(&conn, work_id)?.context("文献已移除")?;
        let current = work
            .files
            .iter()
            .filter(|f| matches!(f.role.as_str(), "md" | "remote-report"))
            .min_by_key(|f| crate::read::priority(f))
            .map(|f| f.path.clone());
        let can_restore: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key=?1)",
            [format!("md-history:{work_id}")],
            |r| r.get(0),
        )?;
        return Ok(PdfFetchReport {
            work_id: work_id.to_owned(),
            pdf: same.path.clone(),
            md: None,
            previous: current.clone(),
            current,
            can_restore,
            warnings: vec!["内容与已有 PDF 相同，未新增版本".into()],
        });
    }

    // Convert before switching. A conversion failure still attaches the PDF,
    // but leaves the old Markdown current.
    let mut warnings = vec![];
    let version_count = existing_pdfs.len();
    let mut pending = None;
    let mut new_md: Option<PathBuf> = None;
    if let Err(err) = fs::create_dir_all(cfg.data_dir.join("text").join("versions")) {
        warnings.push(format!("无法创建版本目录：{err}"));
    } else {
        match tempfile::Builder::new()
            .prefix("pdf-refetch-")
            .tempdir_in(cfg.data_dir.join("text").join("versions"))
        {
            Ok(dir) => {
                let stem = if version_count == 0 {
                    "paper".to_string()
                } else {
                    format!("paper-v{}", version_count + 1)
                };
                let md_target = dir.path().join(format!("{stem}.md"));
                match convert::convert_pdf(&pdf, &md_target) {
                    Ok(text) if text.text_status == "available" => {
                        new_md = Some(md_target);
                        pending = Some(dir);
                    }
                    Ok(_) => warnings.push("新 PDF 已保留，但转换正文太少，未切换 Markdown".into()),
                    Err(err) => {
                        warnings.push(format!("新 PDF 已保留，但 Markdown 转换失败：{err:#}"));
                    }
                }
            }
            Err(err) => warnings.push(format!("无法创建转换目录：{err}")),
        }
    }

    let changed = match versions::apply_refetch(cfg, work_id, &pdf, new_md.as_deref()) {
        Ok(changed) => changed,
        Err(err) => {
            if !existed {
                let _ = fs::remove_file(&pdf);
            }
            record_pdf_failure(cfg, work_id, &err);
            return Err(err);
        }
    };
    if let Some(dir) = pending {
        let _ = dir.keep();
    }
    Ok(PdfFetchReport {
        work_id: work_id.to_owned(),
        pdf,
        md: new_md,
        previous: changed.previous,
        current: changed.current,
        can_restore: changed.can_restore,
        warnings,
    })
}

/// Hidden TUI helper: runs in its own process group with a stdin watchdog so
/// Esc closes the pipe and terminates Playwright/Chromium immediately.
pub(crate) fn fetch_pdf_worker(
    cfg: &Config,
    work_id: &str,
    force: bool,
    no_browser: bool,
) -> Result<()> {
    let group = setsid()?;
    thread::spawn(move || {
        let stdin = io::stdin();
        let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
        loop {
            let timeout = Timespec::try_from(Duration::from_secs(3600)).unwrap();
            if poll(&mut fds, Some(&timeout)) != Err(rustix::io::Errno::INTR) {
                break;
            }
        }
        let _ = kill_process_group(group, Signal::KILL);
    });
    let reply: Result<PdfFetchReport, (i32, String)> =
        refetch_pdf(cfg, work_id, force, !no_browser)
            .map_err(|err| (exit_code(&err), format!("{err:#}")));
    serde_json::to_writer(io::stdout().lock(), &reply)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_labels_cover_expected_codes() {
        let failure = PdfFailure {
            code: "challenge".into(),
            message: "blocked".into(),
            at: 1,
        };
        assert_eq!(failure.label(), "需要人机验证");
        assert_eq!(
            PdfFailure {
                code: "challenge-loop".into(),
                message: String::new(),
                at: 1
            }
            .label(),
            "验证循环（检查浏览器或代理）"
        );
        assert_eq!(
            PdfFailure {
                code: "chrome-unconfigured".into(),
                message: String::new(),
                at: 1
            }
            .label(),
            "未配置 Chrome 路径（按 5 设置）"
        );
        assert_eq!(
            PdfFailure {
                code: "chrome-missing".into(),
                message: String::new(),
                at: 1
            }
            .label(),
            "Chrome 路径无效（按 5 设置）"
        );
        assert_eq!(reason_of(&fail_pdf("login", "x")), "login");
    }
}
