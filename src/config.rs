use std::env;
use std::path::{Path, PathBuf};
use std::{fs, io::Write};

use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;

fn config_dir() -> Result<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(xdg).join("paperlit"));
    }
    let home = env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .context("neither XDG_CONFIG_HOME nor HOME is set")?;
    Ok(PathBuf::from(home).join(".config/paperlit"))
}

/// Only this layer may be written by paperlit.
fn user_config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("settings.toml"))
}

/// Home Manager may supply a read-only symlink. Never write through it.
fn system_config_path() -> Result<PathBuf> {
    if let Some(path) = env::var_os("PAPERLIT_SYSTEM_CONFIG").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    Ok(config_dir()?.join("config.toml"))
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileConfig {
    #[serde(default)]
    pub(crate) remote_source: Option<toml::Spanned<String>>,
    #[serde(default)]
    pub(crate) chrome_path: Option<toml::Spanned<String>>,
    #[serde(default)]
    pub(crate) browser_timeout: Option<toml::Spanned<i64>>,
    #[serde(default)]
    pub(crate) grab_dir: Option<toml::Spanned<String>>,
    #[serde(default)]
    pub(crate) allow_browser: Option<toml::Spanned<bool>>,
    #[serde(default)]
    pub(crate) pdf: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) md: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) custom: Option<Vec<CustomEntry>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CustomEntry {
    pub(crate) key: char,
    pub(crate) label: String,
    pub(crate) args: Vec<String>,
}

pub(crate) struct Layer {
    pub(crate) raw: FileConfig,
}

fn read_layer(path: &Path) -> Result<Option<Layer>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let raw = toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    Ok(Some(Layer { raw }))
}

pub(crate) fn user_layer() -> Result<Option<Layer>> {
    read_layer(&user_config_path()?)
}

pub(crate) fn system_layer() -> Result<Option<Layer>> {
    read_layer(&system_config_path()?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Default,
    System,
    User,
    Env,
}

impl Origin {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Default => "内置默认",
            Self::System => "Nix 默认",
            Self::User => "用户",
            Self::Env => "环境变量",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Field<T> {
    pub value: T,
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub(crate) struct Settings {
    pub remote_source: Field<String>,
    pub chrome_path: Field<Option<PathBuf>>,
    pub browser_timeout: Field<u64>,
    pub grab_dir: Field<PathBuf>,
    pub allow_browser: Field<bool>,
    pub user_path: PathBuf,
    pub system_path: PathBuf,
    pub browser_cache: PathBuf,
}

fn nonempty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
}

pub(crate) fn expand_path(raw: &str) -> PathBuf {
    let raw = raw.trim();
    if raw == "~" {
        if let Ok(home) = home_dir() {
            return home;
        }
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Ok(home) = home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(raw)
}

fn parse_timeout_env(value: &str) -> Result<u64> {
    let seconds: f64 = value
        .trim()
        .parse()
        .with_context(|| format!("invalid PAPERLIT_BROWSER_TIMEOUT: {value:?}"))?;
    ensure!(
        seconds.is_finite() && seconds >= 0.0,
        "invalid PAPERLIT_BROWSER_TIMEOUT: {value:?}"
    );
    Ok(seconds.round() as u64)
}

pub(crate) fn settings() -> Result<Settings> {
    let user = user_layer()?;
    let system = system_layer()?;
    let user_raw = user.as_ref().map(|layer| &layer.raw);
    let system_raw = system.as_ref().map(|layer| &layer.raw);
    let user_path = user_config_path()?;
    let system_path = system_config_path()?;

    let remote_source = if let Some(value) = env::var("PAPERLIT_REMOTE_SOURCE")
        .ok()
        .as_deref()
        .and_then(|v| nonempty(Some(v)))
    {
        Field {
            value,
            origin: Origin::Env,
        }
    } else if let Some(value) = nonempty(
        user_raw
            .and_then(|r| r.remote_source.as_ref())
            .map(|s| s.as_ref().as_str()),
    ) {
        Field {
            value,
            origin: Origin::User,
        }
    } else if let Some(value) = nonempty(
        system_raw
            .and_then(|r| r.remote_source.as_ref())
            .map(|s| s.as_ref().as_str()),
    ) {
        Field {
            value,
            origin: Origin::System,
        }
    } else {
        Field {
            value: "keyword".into(),
            origin: Origin::Default,
        }
    };

    let chrome_path = if let Some(value) = env::var("PAPERLIT_CHROME_PATH")
        .ok()
        .as_deref()
        .and_then(|v| nonempty(Some(v)))
    {
        Field {
            value: Some(expand_path(&value)),
            origin: Origin::Env,
        }
    } else if let Some(value) = nonempty(
        user_raw
            .and_then(|r| r.chrome_path.as_ref())
            .map(|s| s.as_ref().as_str()),
    ) {
        Field {
            value: Some(expand_path(&value)),
            origin: Origin::User,
        }
    } else if let Some(value) = nonempty(
        system_raw
            .and_then(|r| r.chrome_path.as_ref())
            .map(|s| s.as_ref().as_str()),
    ) {
        Field {
            value: Some(expand_path(&value)),
            origin: Origin::System,
        }
    } else {
        Field {
            value: None,
            origin: Origin::Default,
        }
    };

    let browser_timeout = if let Ok(value) = env::var("PAPERLIT_BROWSER_TIMEOUT") {
        Field {
            value: parse_timeout_env(&value)?,
            origin: Origin::Env,
        }
    } else if let Some(value) = user_raw.and_then(|r| r.browser_timeout.as_ref()) {
        let value = *value.as_ref();
        ensure!(
            (0..=86_400).contains(&value),
            "browser_timeout must be between 0 and 86400 seconds"
        );
        Field {
            value: value as u64,
            origin: Origin::User,
        }
    } else if let Some(value) = system_raw.and_then(|r| r.browser_timeout.as_ref()) {
        let value = *value.as_ref();
        ensure!(
            (0..=86_400).contains(&value),
            "browser_timeout must be between 0 and 86400 seconds"
        );
        Field {
            value: value as u64,
            origin: Origin::System,
        }
    } else {
        Field {
            value: 600,
            origin: Origin::Default,
        }
    };

    let grab_dir = if let Some(value) = env::var("PAPERLIT_GRAB_DIR")
        .ok()
        .as_deref()
        .and_then(|v| nonempty(Some(v)))
    {
        Field {
            value: expand_path(&value),
            origin: Origin::Env,
        }
    } else if let Some(value) = nonempty(
        user_raw
            .and_then(|r| r.grab_dir.as_ref())
            .map(|s| s.as_ref().as_str()),
    ) {
        Field {
            value: expand_path(&value),
            origin: Origin::User,
        }
    } else if let Some(value) = nonempty(
        system_raw
            .and_then(|r| r.grab_dir.as_ref())
            .map(|s| s.as_ref().as_str()),
    ) {
        Field {
            value: expand_path(&value),
            origin: Origin::System,
        }
    } else {
        Field {
            value: PathBuf::from("/tmp/paperlit-grab"),
            origin: Origin::Default,
        }
    };

    let allow_browser = if env::var("PAPERLIT_NO_BROWSER").ok().as_deref() == Some("1") {
        Field {
            value: false,
            origin: Origin::Env,
        }
    } else if let Some(value) = user_raw.and_then(|r| r.allow_browser.as_ref()) {
        Field {
            value: *value.as_ref(),
            origin: Origin::User,
        }
    } else if let Some(value) = system_raw.and_then(|r| r.allow_browser.as_ref()) {
        Field {
            value: *value.as_ref(),
            origin: Origin::System,
        }
    } else {
        Field {
            value: true,
            origin: Origin::Default,
        }
    };

    let browser_cache = browser_cache_dir()?;
    Ok(Settings {
        remote_source,
        chrome_path,
        browser_timeout,
        grab_dir,
        allow_browser,
        user_path,
        system_path,
        browser_cache,
    })
}

pub(crate) fn browser_cache_dir() -> Result<PathBuf> {
    if let Some(path) = env::var_os("PAPERLIT_BROWSER_CACHE").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    if let Some(xdg) = env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(xdg).join("paperlit/browser"));
    }
    Ok(home_dir()?.join(".cache/paperlit/browser"))
}

pub(crate) fn remote_source() -> Result<String> {
    Ok(settings()?.remote_source.value)
}

pub(crate) fn chrome_path() -> Result<Option<PathBuf>> {
    Ok(settings()?.chrome_path.value)
}

pub(crate) fn browser_timeout() -> Result<u64> {
    Ok(settings()?.browser_timeout.value)
}

pub(crate) fn allow_browser() -> Result<bool> {
    Ok(settings()?.allow_browser.value)
}

pub(crate) fn grab_dir() -> Result<PathBuf> {
    Ok(settings()?.grab_dir.value)
}

pub(crate) fn validate_chrome_path(path: &Path) -> std::result::Result<(), String> {
    let meta = fs::metadata(path).map_err(|_| "路径不存在或不可访问".to_string())?;
    if !meta.is_file() {
        return Err("路径不是文件".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err("文件不可执行".into());
        }
    }
    Ok(())
}

fn toml_string(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn setting_span(raw: &FileConfig, key: &str) -> Option<std::ops::Range<usize>> {
    match key {
        "remote_source" => raw.remote_source.as_ref().map(|v| v.span()),
        "chrome_path" => raw.chrome_path.as_ref().map(|v| v.span()),
        "browser_timeout" => raw.browser_timeout.as_ref().map(|v| v.span()),
        "grab_dir" => raw.grab_dir.as_ref().map(|v| v.span()),
        "allow_browser" => raw.allow_browser.as_ref().map(|v| v.span()),
        _ => None,
    }
}

/// Replace only the TOML value span in the user layer. Leave comments, arrays,
/// system defaults and custom commands intact.
fn save_user_value(key: &str, literal: String) -> Result<()> {
    let path = user_config_path()?;
    if path.is_symlink() {
        bail!(
            "refusing to replace symlink {}; keep this file writable and let Nix manage {}",
            path.display(),
            system_config_path()?.display()
        );
    }
    let mut text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let raw: FileConfig = if text.trim().is_empty() {
        FileConfig::default()
    } else {
        toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?
    };
    if let Some(span) = setting_span(&raw, key) {
        text.replace_range(span, &literal);
    } else {
        text.insert_str(0, &format!("{key} = {literal}\n"));
    }
    let dir = path.parent().context("missing config directory")?;
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(&path)?;
    Ok(())
}

// spec has already been validated against the fixed list of strategies.
pub(crate) fn save_remote_source(spec: &str) -> Result<()> {
    save_user_value("remote_source", toml_string(spec))
}

pub(crate) fn save_chrome_path(raw: &str) -> Result<()> {
    save_user_value("chrome_path", toml_string(raw.trim()))
}

pub(crate) fn save_browser_timeout(seconds: u64) -> Result<()> {
    ensure!(
        seconds <= 86_400,
        "browser_timeout must be between 0 and 86400 seconds"
    );
    save_user_value("browser_timeout", seconds.to_string())
}

pub(crate) fn save_grab_dir(raw: &str) -> Result<()> {
    save_user_value("grab_dir", toml_string(raw.trim()))
}

pub(crate) fn save_allow_browser(enabled: bool) -> Result<()> {
    save_user_value(
        "allow_browser",
        if enabled { "true" } else { "false" }.to_string(),
    )
}

/// Runtime paths.  `PAPERLIT_DATA` / `PAPERLIT_ROOT` / `PAPERLIT_MODEL_DIR`
/// follow REQUIREMENTS.md section 10.
#[derive(Debug, Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    pub corpus_root: PathBuf,
    pub model_dir: Option<PathBuf>,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let data_dir = data_dir()?;
        Ok(Self {
            corpus_root: env_path("PAPERLIT_ROOT", &data_dir.join("library")),
            data_dir,
            model_dir: env::var_os("PAPERLIT_MODEL_DIR").map(PathBuf::from),
        })
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("catalog.db")
    }

    pub fn with_corpus_root(mut self, root: Option<&Path>) -> Self {
        if let Some(root) = root {
            self.corpus_root = root.to_path_buf();
        }
        self
    }
}

pub fn home_dir() -> Result<PathBuf> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME is not set")
}

fn env_path(key: &str, default: &Path) -> PathBuf {
    env::var_os(key)
        .map(PathBuf::from)
        .unwrap_or_else(|| default.to_path_buf())
}

pub fn data_dir() -> Result<PathBuf> {
    if let Some(p) = env::var_os("PAPERLIT_DATA") {
        return Ok(PathBuf::from(p));
    }
    if let Some(xdg) = env::var_os("XDG_DATA_HOME") {
        return Ok(PathBuf::from(xdg).join("paperlit"));
    }
    Ok(home_dir()?.join(".local/share/paperlit"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_string_escapes_quotes_and_backslashes() {
        assert_eq!(toml_string(r#"a"b\c"#), r#""a\"b\\c""#);
    }

    #[test]
    fn timeout_env_accepts_zero_and_rejects_negative() {
        assert_eq!(parse_timeout_env("0").unwrap(), 0);
        assert_eq!(parse_timeout_env("42.6").unwrap(), 43);
        assert!(parse_timeout_env("-1").is_err());
        assert!(parse_timeout_env("NaN").is_err());
    }

    #[test]
    fn chrome_path_validation_checks_existence_and_execute_bit() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        assert!(validate_chrome_path(&missing).is_err());
        let file = dir.path().join("chrome");
        fs::write(&file, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&file).unwrap().permissions();
            perms.set_mode(0o644);
            fs::set_permissions(&file, perms).unwrap();
            assert!(validate_chrome_path(&file).is_err());
            let mut perms = fs::metadata(&file).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&file, perms).unwrap();
        }
        assert!(validate_chrome_path(&file).is_ok());
        assert!(validate_chrome_path(dir.path()).is_err());
    }
}
