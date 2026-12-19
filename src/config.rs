use std::env;
use std::path::{Path, PathBuf};
use std::{fs, io::Write};

use anyhow::{Context, Result};

pub(crate) fn config_path() -> Result<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(xdg).join("paperlit/config.toml"));
    }
    let home = env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .context("neither XDG_CONFIG_HOME nor HOME is set")?;
    Ok(PathBuf::from(home).join(".config/paperlit/config.toml"))
}

#[derive(serde::Deserialize)]
struct Preferences {
    remote_source: Option<toml::Spanned<String>>,
}

fn preferences() -> Result<(PathBuf, String, Preferences)> {
    let path = config_path()?;
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let prefs = toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    Ok((path, text, prefs))
}

pub(crate) fn remote_source() -> Result<String> {
    Ok(preferences()?
        .2
        .remote_source
        .map(|s| s.into_inner())
        .unwrap_or_else(|| "keyword".into()))
}

/// Replace only the TOML value span. Leave comments, arrays and custom commands intact.
pub(crate) fn save_remote_source(spec: &str) -> Result<()> {
    let (path, mut text, prefs) = preferences()?;
    anyhow::ensure!(
        !path.is_symlink(),
        "refusing to replace symlink {}; set remote_source in its managed config",
        path.display()
    );
    // spec has already been validated against the fixed list of strategies.
    let value = format!("\"{spec}\"");
    if let Some(old) = prefs.remote_source {
        text.replace_range(old.span(), &value);
    } else {
        text.insert_str(0, &format!("remote_source = {value}\n"));
    }
    let dir = path.parent().context("missing config directory")?;
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(&path)?;
    Ok(())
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
