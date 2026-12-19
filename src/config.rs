use std::env;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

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
