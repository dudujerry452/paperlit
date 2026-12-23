//! Semantic index: ONNX Runtime (via `ort`) + `tokenizers`, SQLite BLOB vectors.
//!
//! Model: multilingual-e5-base, fp16 ONNX, 768 dimensions.  Passages are
//! prefixed with `passage: ` and queries with `query: `, masked-mean pooled and
//! L2-normalised (REQUIREMENTS.md 8.5/8.6).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use tokenizers::Tokenizer;

use crate::chunk::chunk_text;
use crate::config::{home_dir, Config};
use crate::db::{self, load_work, open_optional_readonly, open_optional_rw};
use crate::error::unavailable;
use crate::metadata::sha256_file;
use crate::model::Hit;

pub const MODEL_ID: &str = "multilingual-e5-base";
pub const MODEL_VERSION: &str = "2026-11-25";
pub const QUERY_PREFIX: &str = "query: ";
pub const PASSAGE_PREFIX: &str = "passage: ";
const CHUNK_CONFIG: &str = "tokens=400,overlap=64,max=500";
const SEMANTIC_SCHEMA_VERSION: i64 = 1;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ManifestFile {
    pub name: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Manifest {
    pub model_id: String,
    pub version: String,
    pub dim: usize,
    pub max_tokens: usize,
    pub pooling: String,
    pub normalize: bool,
    pub query_prefix: String,
    pub passage_prefix: String,
    pub license: String,
    pub source: String,
    pub hf_revision: String,
    pub files: Vec<ManifestFile>,
}

#[derive(Debug, Clone)]
pub struct ModelDir {
    pub dir: PathBuf,
    pub manifest: Manifest,
}

impl ModelDir {
    pub fn model_path(&self) -> PathBuf {
        self.dir.join("model.onnx")
    }
    pub fn tokenizer_path(&self) -> PathBuf {
        self.dir.join("tokenizer.json")
    }
    pub fn model_sha256(&self) -> Option<&str> {
        self.manifest
            .files
            .iter()
            .find(|f| f.name == "model.onnx")
            .map(|f| f.sha256.as_str())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelInfo {
    pub dir: PathBuf,
    pub model_id: String,
    pub version: String,
    pub dim: usize,
    pub max_tokens: usize,
    pub pooling: String,
    pub normalize: bool,
    pub license: String,
    pub source: String,
    pub hf_revision: String,
    pub model_sha256: Option<String>,
    pub tokenizer_sha256: Option<String>,
    pub read_only: bool,
    pub ort_dylib: Option<String>,
    pub ok: bool,
    pub problems: Vec<String>,
}

pub fn resolve_model_dir(explicit: Option<&Path>) -> Result<ModelDir> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = explicit {
        candidates.push(p.to_path_buf());
    }
    if let Some(p) = std::env::var_os("PAPERLIT_MODEL_DIR") {
        candidates.push(PathBuf::from(p));
    }
    if let Some(p) = std::env::var_os("PAPERLIT_NIX_MODEL_DIR") {
        candidates.push(PathBuf::from(p));
    }
    if let Ok(home) = home_dir() {
        candidates.push(
            home.join("shared/paperlit/models")
                .join(MODEL_ID)
                .join(MODEL_VERSION),
        );
    }
    for candidate in candidates {
        let dirs = [
            candidate.clone(),
            candidate.join(MODEL_ID).join(MODEL_VERSION),
        ];
        for dir in dirs {
            if dir.join("model.onnx").is_file() && dir.join("tokenizer.json").is_file() {
                return load_manifest(dir);
            }
        }
    }
    Err(unavailable(format!(
        "semantic model not found; set PAPERLIT_MODEL_DIR or place it at \
         ~/shared/paperlit/models/{MODEL_ID}/{MODEL_VERSION} \
         (model.onnx + tokenizer.json + model.json + LICENSE)"
    )))
}

fn load_manifest(dir: PathBuf) -> Result<ModelDir> {
    let manifest_path = dir.join("model.json");
    let manifest: Manifest = serde_json::from_str(
        &fs::read_to_string(&manifest_path)
            .with_context(|| format!("reading {}", manifest_path.display()))?,
    )
    .with_context(|| format!("parsing {}", manifest_path.display()))?;
    if manifest.dim == 0 || manifest.max_tokens < 64 {
        anyhow::bail!("invalid model manifest in {}", dir.display());
    }
    Ok(ModelDir { dir, manifest })
}

pub fn model_info(explicit: Option<&Path>) -> Result<ModelInfo> {
    let model = resolve_model_dir(explicit)?;
    let mut problems = Vec::new();
    let mut model_sha256 = None;
    let mut tokenizer_sha256 = None;
    for (name, slot) in [
        ("model.onnx", &mut model_sha256),
        ("tokenizer.json", &mut tokenizer_sha256),
    ] {
        let path = model.dir.join(name);
        match sha256_file(&path) {
            Ok((sha, _)) => {
                let expected = model
                    .manifest
                    .files
                    .iter()
                    .find(|f| f.name == name)
                    .map(|f| f.sha256.clone());
                if let Some(expected) = expected {
                    if expected != sha {
                        problems.push(format!("{name}: sha256 {sha} != manifest {expected}"));
                    }
                }
                *slot = Some(sha);
            }
            Err(err) => problems.push(format!("{name}: {err}")),
        }
    }
    let read_only = fs::metadata(&model.dir)
        .map(|m| m.permissions().readonly())
        .unwrap_or(true);
    Ok(ModelInfo {
        dir: model.dir.clone(),
        model_id: model.manifest.model_id.clone(),
        version: model.manifest.version.clone(),
        dim: model.manifest.dim,
        max_tokens: model.manifest.max_tokens,
        pooling: model.manifest.pooling.clone(),
        normalize: model.manifest.normalize,
        license: model.manifest.license.clone(),
        source: model.manifest.source.clone(),
        hf_revision: model.manifest.hf_revision.clone(),
        model_sha256,
        tokenizer_sha256,
        read_only,
        ort_dylib: std::env::var("ORT_DYLIB_PATH").ok(),
        ok: problems.is_empty(),
        problems,
    })
}

/// In-process embedder.  Model loading is lazy: `search`/`reindex` create one
/// and reuse it for all texts in that command.
pub struct Embedder {
    _env: ort::environment::Environment,
    session: ort::session::Session,
    tokenizer: Tokenizer,
    dim: usize,
    has_type_ids: bool,
    model: ModelDir,
}

impl Embedder {
    pub fn load(model: ModelDir) -> Result<Self> {
        let dylib = std::env::var("ORT_DYLIB_PATH").map_err(|_| {
            unavailable(
                "ORT_DYLIB_PATH is not set; run inside `nix develop` or point it at \
                 libonnxruntime.so",
            )
        })?;
        let env = ort::init_from(&dylib)
            .map_err(|e| anyhow::anyhow!("loading ONNX Runtime {dylib}: {e}"))?
            .build()
            .map_err(|e| anyhow::anyhow!("initializing ONNX Runtime: {e}"))?;
        // Level1 avoids an ORT 1.23 SimplifiedLayerNormFusion incompatibility
        // in the fp16 graph while keeping basic rewrites.
        let session = ort::session::Session::builder(&env)?
            .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level1)
            .map_err(|e| anyhow::anyhow!("session options: {e}"))?
            .commit_from_file(model.model_path())
            .map_err(|e| anyhow::anyhow!("loading {}: {e}", model.model_path().display()))?;
        let tokenizer = Tokenizer::from_file(model.tokenizer_path())
            .map_err(|e| anyhow::anyhow!("loading tokenizer: {e}"))?;
        let dim = model.manifest.dim;
        let has_type_ids = session
            .inputs()
            .iter()
            .any(|input| input.name() == "token_type_ids");
        Ok(Self {
            _env: env,
            session,
            tokenizer,
            dim,
            has_type_ids,
            model,
        })
    }

    pub fn model(&self) -> &ModelDir {
        &self.model
    }

    pub fn embed(&mut self, text: &str, prefix: &str) -> Result<Vec<f32>> {
        let input = format!("{prefix}{text}");
        let encoding = self
            .tokenizer
            .encode(input, true)
            .map_err(|e| anyhow::anyhow!("tokenize: {e}"))?;
        let mut ids: Vec<i64> = encoding.get_ids().iter().map(|i| *i as i64).collect();
        let mut mask: Vec<i64> = encoding
            .get_attention_mask()
            .iter()
            .map(|i| *i as i64)
            .collect();
        let mut types: Vec<i64> = encoding.get_type_ids().iter().map(|i| *i as i64).collect();
        // Model max is 512 including <s> and </s>.
        const MAX: usize = 512;
        if ids.len() > MAX {
            ids.truncate(MAX);
            mask.truncate(MAX);
            types.truncate(MAX);
        }
        let seq = ids.len();
        let outputs = if self.has_type_ids {
            self.session
                .run(ort::inputs![
                    "input_ids" => ort::value::Tensor::from_array(([1usize, seq], ids))?,
                    "attention_mask" => ort::value::Tensor::from_array(([1usize, seq], mask.clone()))?,
                    "token_type_ids" => ort::value::Tensor::from_array(([1usize, seq], types))?,
                ])
                .map_err(|e| anyhow::anyhow!("inference: {e}"))?
        } else {
            // XLM-R based checkpoints (including multilingual-e5-base/large)
            // do not use token_type_ids.
            self.session
                .run(ort::inputs![
                    "input_ids" => ort::value::Tensor::from_array(([1usize, seq], ids))?,
                    "attention_mask" => ort::value::Tensor::from_array(([1usize, seq], mask.clone()))?,
                ])
                .map_err(|e| anyhow::anyhow!("inference: {e}"))?
        };
        let (shape, data) = outputs["last_hidden_state"]
            .try_extract_tensor::<f32>()
            .map_err(|e| anyhow::anyhow!("extracting last_hidden_state: {e}"))?;
        let dims: &[i64] = shape.as_ref();
        if dims.len() != 3
            || dims[0] != 1
            || dims[1] as usize != seq
            || dims[2] as usize != self.dim
        {
            anyhow::bail!("unexpected model output shape {dims:?}");
        }
        let mut pooled = vec![0f32; self.dim];
        let mut count = 0f32;
        for (t, weight) in mask.iter().enumerate() {
            if *weight == 0 {
                continue;
            }
            count += 1.0;
            for (d, p) in pooled.iter_mut().enumerate() {
                *p += data[t * self.dim + d];
            }
        }
        if count > 0.0 {
            for p in &mut pooled {
                *p /= count;
            }
        }
        let norm = pooled.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            for p in &mut pooled {
                *p /= norm;
            }
        }
        Ok(pooled)
    }

    pub fn chunk(&self, text: &str) -> Result<Vec<crate::chunk::Chunk>> {
        chunk_text(&self.tokenizer, text)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SemanticStats {
    pub works_indexed: i64,
    pub works_total: i64,
    pub files_indexed: i64,
    pub chunks: i64,
    pub coverage: f64,
    pub dim: Option<i64>,
    pub model_id: Option<String>,
    pub model_sha256: Option<String>,
    pub elapsed_ms: u128,
}

struct IndexedFile {
    work_id: String,
    file_id: String,
    path: PathBuf,
    pages: Option<i64>,
    chunks: Vec<(crate::chunk::Chunk, Vec<f32>)>,
}

pub fn reindex(cfg: &Config, explicit_model: Option<&Path>) -> Result<SemanticStats> {
    let started = Instant::now();
    let model = resolve_model_dir(explicit_model)?;
    let Some(conn) = open_optional_rw(&cfg.db_path())? else {
        return Err(unavailable("catalog not initialized; run `paperlit init`"));
    };
    let works_total: i64 = conn.query_row(
        "SELECT count(*) FROM works WHERE status='curated'",
        [],
        |r| r.get(0),
    )?;
    let mut embedder = Embedder::load(model)?;
    let model_id = embedder.model().manifest.model_id.clone();
    let model_sha = embedder
        .model()
        .model_sha256()
        .unwrap_or_default()
        .to_string();
    let dim = embedder.dim as i64;

    // Read + embed outside the write transaction; then swap the index atomically.
    let files = {
        let mut stmt = conn.prepare(
            "SELECT w.work_id, f.file_id, f.path
             FROM works w JOIN files f ON f.work_id = w.work_id
             WHERE w.status='curated' AND f.role IN ('md','note','remote-report')
               AND f.text_status='available'
               AND (f.role!='md' OR f.text_quality='regenerated' OR NOT EXISTS
                    (SELECT 1 FROM files v WHERE v.work_id=w.work_id AND v.role='md' AND v.text_quality='regenerated'))
             ORDER BY w.work_id, f.role, f.path",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut files = Vec::new();
        for row in rows {
            let (work_id, file_id, path) = row?;
            let path = PathBuf::from(path);
            let text = match fs::read_to_string(&path) {
                Ok(t) => t,
                Err(_) => continue,
            };
            let chunks = embedder.chunk(&text)?;
            let pages = chunks.iter().filter_map(|c| c.page).max();
            let mut embedded = Vec::with_capacity(chunks.len());
            for chunk in chunks {
                let vector = embedder.embed(&chunk.text, PASSAGE_PREFIX)?;
                embedded.push((chunk, vector));
            }
            files.push(IndexedFile {
                work_id,
                file_id,
                path,
                pages,
                chunks: embedded,
            });
        }
        files
    };

    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM chunks", [])?;
    let mut chunk_count = 0i64;
    for file in &files {
        for (chunk, vector) in &file.chunks {
            tx.execute(
                "INSERT INTO chunks(
                    chunk_id, file_id, work_id, ordinal, page, char_start, char_end,
                    text, vector, dim, model_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    format!("{}-{}", file.file_id, chunk.ordinal),
                    file.file_id,
                    file.work_id,
                    chunk.ordinal,
                    chunk.page,
                    chunk.char_start as i64,
                    chunk.char_end as i64,
                    chunk.text,
                    vector_bytes(vector),
                    dim,
                    model_id
                ],
            )?;
            chunk_count += 1;
        }
        if let Some(pages) = file.pages {
            tx.execute(
                "UPDATE files SET pages=?2 WHERE file_id=?1",
                params![file.file_id, pages],
            )?;
        }
        let _ = &file.path;
    }
    let works_indexed: i64 =
        tx.query_row("SELECT count(DISTINCT work_id) FROM chunks", [], |r| {
            r.get(0)
        })?;
    let coverage = if works_total > 0 {
        works_indexed as f64 / works_total as f64
    } else {
        0.0
    };
    for (key, value) in [
        ("semantic_model_id", model_id.clone()),
        ("semantic_model_sha256", model_sha.clone()),
        ("semantic_dim", dim.to_string()),
        ("semantic_chunk_config", CHUNK_CONFIG.to_string()),
        (
            "semantic_schema_version",
            SEMANTIC_SCHEMA_VERSION.to_string(),
        ),
        ("semantic_works_indexed", works_indexed.to_string()),
        ("semantic_coverage", format!("{coverage:.6}")),
        ("semantic_indexed_at", db::now().to_string()),
    ] {
        tx.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
    }
    tx.commit()?;
    Ok(SemanticStats {
        works_indexed,
        works_total,
        files_indexed: files.len() as i64,
        chunks: chunk_count,
        coverage,
        dim: Some(dim),
        model_id: Some(model_id),
        model_sha256: Some(model_sha),
        elapsed_ms: started.elapsed().as_millis(),
    })
}

fn vector_bytes(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for f in v {
        out.extend_from_slice(&f.to_le_bytes());
    }
    out
}

fn bytes_vector(b: &[u8]) -> Option<Vec<f32>> {
    if b.len() % 4 != 0 {
        return None;
    }
    Some(
        b.chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect(),
    )
}

pub fn coverage(conn: &Connection) -> Result<f64> {
    let works_total: i64 = conn.query_row(
        "SELECT count(*) FROM works WHERE status='curated'",
        [],
        |r| r.get(0),
    )?;
    if works_total == 0 {
        return Ok(0.0);
    }
    let indexed: i64 = conn.query_row(
        "SELECT count(DISTINCT c.work_id) FROM chunks c JOIN works w ON w.work_id=c.work_id WHERE w.status='curated'",
        [], |r| r.get(0),
    )?;
    Ok(indexed as f64 / works_total as f64)
}

pub fn index_meta(conn: &Connection) -> Result<HashMap<String, String>> {
    let mut stmt = conn.prepare("SELECT key, value FROM meta WHERE key LIKE 'semantic_%'")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut map = HashMap::new();
    for row in rows {
        let (k, v) = row?;
        map.insert(k, v);
    }
    Ok(map)
}

#[derive(Debug, Clone)]
pub struct SearchOptions {
    pub limit: usize,
    pub model_dir: Option<PathBuf>,
}

pub fn search(cfg: &Config, query: &str, opts: &SearchOptions) -> Result<Vec<Hit>> {
    let Some(conn) = open_optional_readonly(&cfg.db_path())? else {
        return Err(unavailable("catalog not initialized; run `paperlit init`"));
    };
    let chunk_count: i64 = conn.query_row("SELECT count(*) FROM chunks", [], |r| r.get(0))?;
    if chunk_count == 0 {
        return Err(unavailable(
            "semantic index is empty; run `paperlit reindex --semantic`",
        ));
    }
    let model = resolve_model_dir(opts.model_dir.as_deref())?;
    let mut embedder = Embedder::load(model)?;
    let qvec = embedder.embed(query, QUERY_PREFIX)?;
    let cov = coverage(&conn)?;

    #[derive(Default)]
    struct Best {
        score: f32,
        page: Option<i64>,
        text: String,
    }
    let mut best: HashMap<String, Best> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT c.work_id, c.page, c.text, c.vector, c.dim
             FROM chunks c JOIN works w ON w.work_id = c.work_id
             WHERE w.status='curated' AND c.vector IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Vec<u8>>(3)?,
                r.get::<_, Option<i64>>(4)?,
            ))
        })?;
        for row in rows {
            let (work_id, page, text, blob, dim) = row?;
            if dim.is_some_and(|d| d as usize != qvec.len()) {
                continue;
            }
            let Some(vec) = bytes_vector(&blob) else {
                continue;
            };
            if vec.len() != qvec.len() {
                continue;
            }
            let score: f32 = vec.iter().zip(&qvec).map(|(a, b)| a * b).sum();
            let entry = best.entry(work_id).or_default();
            if score > entry.score {
                entry.score = score;
                entry.page = page;
                entry.text = text;
            }
        }
    }
    let mut ranked: Vec<(String, Best)> = best.into_iter().collect();
    ranked.sort_by(|a, b| b.1.score.total_cmp(&a.1.score));
    let mut hits = Vec::new();
    for (work_id, b) in ranked.into_iter().take(opts.limit.max(1)) {
        let Some(work) = load_work(&conn, &work_id)? else {
            continue;
        };
        let mut hit = Hit::from_work(
            &work,
            b.score.max(0.0) as f64,
            format!("semantic(cos={:.3})", b.score),
        );
        hit.snippet = Some(match b.page {
            Some(page) => format!("p{page} · {}", truncate(&b.text, 260)),
            None => truncate(&b.text, 260),
        });
        hit.coverage = Some(cov);
        hits.push(hit);
    }
    Ok(hits)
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

/// Read semantic index summary for `stats` / `doctor`.
pub fn summary(conn: &Connection) -> Result<SemanticStats> {
    let (chunks, works_indexed, files_indexed): (i64, i64, i64) = conn.query_row(
        "SELECT count(*), count(DISTINCT c.work_id), count(DISTINCT c.file_id)
         FROM chunks c JOIN works w ON w.work_id=c.work_id WHERE w.status='curated'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let works_total: i64 = conn.query_row(
        "SELECT count(*) FROM works WHERE status='curated'",
        [],
        |r| r.get(0),
    )?;
    let meta = index_meta(conn)?;
    Ok(SemanticStats {
        works_indexed,
        works_total,
        files_indexed,
        chunks,
        coverage: if works_total > 0 {
            works_indexed as f64 / works_total as f64
        } else {
            0.0
        },
        dim: meta.get("semantic_dim").and_then(|v| v.parse().ok()),
        model_id: meta.get("semantic_model_id").cloned(),
        model_sha256: meta.get("semantic_model_sha256").cloned(),
        elapsed_ms: 0,
    })
}

/// Used by doctor: does the index match the current model?
pub fn index_model_matches(conn: &Connection, model: &ModelDir) -> Result<Option<String>> {
    let meta = index_meta(conn)?;
    let Some(indexed_sha) = meta.get("semantic_model_sha256") else {
        return Ok(None);
    };
    let Some(current_sha) = model.model_sha256() else {
        return Ok(None);
    };
    if indexed_sha != current_sha {
        Ok(Some(format!(
            "index model {indexed_sha} != current model {current_sha}; run `paperlit reindex --semantic`"
        )))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_roundtrip() {
        let v = vec![0.1f32, -0.2, 0.3];
        assert_eq!(bytes_vector(&vector_bytes(&v)).unwrap(), v);
    }

    #[test]
    fn truncation_is_char_safe() {
        assert_eq!(truncate("相关介质", 2), "相关…");
    }
}
