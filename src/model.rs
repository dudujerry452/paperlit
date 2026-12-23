use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Citation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pages: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Paper,
    Note,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Paper => "paper",
            Kind::Note => "note",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "paper" => Some(Kind::Paper),
            "note" => Some(Kind::Note),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FileRecord {
    pub file_id: String,
    pub work_id: String,
    pub role: String,
    pub path: PathBuf,
    pub sha256: String,
    pub bytes: i64,
    pub text_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_quality: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AliasRecord {
    pub alias: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Work {
    pub work_id: String,
    pub kind: Kind,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub venue: Option<String>,
    pub source: String,
    pub source_id: Option<String>,
    pub source_url: Option<String>,
    #[serde(rename = "abstract", skip_serializing_if = "Option::is_none")]
    pub abstract_text: Option<String>,
    #[serde(flatten)]
    pub citation: Citation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doi: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arxiv_id: Option<String>,
    pub status: String,
    pub origin: String,
    pub authors: Vec<String>,
    pub aliases: Vec<AliasRecord>,
    pub files: Vec<FileRecord>,
    /// Group names this work belongs to (FR-GROUP), sorted.
    pub groups: Vec<String>,
}

impl Work {
    /// Provenance label from FR-PROV-5.
    pub fn label(&self) -> String {
        if self.status == "curated" {
            if self.origin.starts_with("remote:") {
                "[LOCAL·promoted]".to_string()
            } else if (self.kind == Kind::Note || !self.files.is_empty())
                && self.files.iter().all(|f| f.role == "note")
            {
                "[LOCAL·note]".to_string()
            } else {
                "[LOCAL·curated]".to_string()
            }
        } else if self.status == "remote-cache" {
            let source = self
                .origin
                .strip_prefix("remote:")
                .and_then(|s| s.split(':').next())
                .unwrap_or("remote");
            format!("[REMOTE·{source}]")
        } else {
            format!("[LOCAL·{}]", self.status)
        }
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn pdf_path(&self) -> Option<&PathBuf> {
        self.files.iter().find(|f| f.role == "pdf").map(|f| &f.path)
    }
    pub fn md_path(&self) -> Option<&PathBuf> {
        self.files.iter().find(|f| f.role == "md").map(|f| &f.path)
    }
    pub fn note_path(&self) -> Option<&PathBuf> {
        self.files
            .iter()
            .find(|f| f.role == "note")
            .map(|f| &f.path)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub work_id: String,
    #[serde(skip)]
    pub kind: Kind,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<i64>,
    pub authors: Vec<String>,
    pub source: String,
    pub status: String,
    pub origin: String,
    pub paths: Vec<PathBuf>,
    pub roles: Vec<String>,
    pub score: f64,
    pub match_reason: String,
    pub snippet: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doi: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arxiv_id: Option<String>,
    pub coverage: Option<f64>,
}

impl Hit {
    pub fn label(&self) -> String {
        if self.status == "curated" {
            if self.origin.starts_with("remote:") {
                "[LOCAL·promoted]".to_string()
            } else if (self.kind == Kind::Note || !self.roles.is_empty())
                && self.roles.iter().all(|r| r == "note")
            {
                "[LOCAL·note]".to_string()
            } else {
                "[LOCAL·curated]".to_string()
            }
        } else if self.status == "remote-cache" {
            let source = self
                .origin
                .strip_prefix("remote:")
                .and_then(|s| s.split(':').next())
                .unwrap_or("remote");
            format!("[REMOTE·{source}]")
        } else {
            format!("[LOCAL·{}]", self.status)
        }
    }

    pub fn from_work(work: &Work, score: f64, reason: impl Into<String>) -> Self {
        let snippet = match (&work.authors.is_empty(), work.year) {
            (false, Some(y)) => Some(format!("{} ({y})", work.authors.join(", "))),
            (false, None) => Some(work.authors.join(", ")),
            (true, Some(y)) => Some(format!("{y}")),
            (true, None) => None,
        };
        Self {
            work_id: work.work_id.clone(),
            kind: work.kind,
            title: work.title.clone(),
            year: work.year,
            authors: work.authors.clone(),
            source: work.source().to_string(),
            status: work.status.clone(),
            origin: work.origin.clone(),
            paths: work.files.iter().map(|f| f.path.clone()).collect(),
            roles: work.files.iter().map(|f| f.role.clone()).collect(),
            score,
            match_reason: reason.into(),
            snippet,
            doi: work.doi.clone(),
            arxiv_id: work.arxiv_id.clone(),
            coverage: None,
        }
    }
}
