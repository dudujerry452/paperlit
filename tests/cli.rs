//! End-to-end tests against the real binary.

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde_json::Value;
use tempfile::TempDir;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_paperlit")
}

fn run(data: &Path, args: &[&str]) -> Output {
    run_env(data, args, &[])
}

fn run_env(data: &Path, args: &[&str], extra: &[(&str, String)]) -> Output {
    let mut cmd = Command::new(bin());
    cmd.args(args)
        .env("PAPERLIT_DATA", data)
        .env("XDG_CONFIG_HOME", data.with_extension("config"))
        .env_remove("PAPERLIT_SYSTEM_CONFIG")
        .env_remove("PAPERLIT_ROOT")
        .env_remove("PAPERLIT_MODEL_DIR")
        .env_remove("PAPERLIT_PDF2MD")
        .env_remove("PAPERLIT_CURL")
        .env_remove("PAPERLIT_CHROME_PATH")
        .env_remove("PAPERLIT_REMOTE_SOURCE")
        .env_remove("PAPERLIT_BROWSER_TIMEOUT")
        .env_remove("PAPERLIT_GRAB_DIR")
        .env_remove("PAPERLIT_NO_BROWSER")
        .env_remove("PAPERLIT_BROWSER_PYTHON")
        .env_remove("PAPERLIT_BROWSER_SCRIPT")
        .env_remove("ALPHAXIV_API_URL")
        .env_remove("ALPHAXIV_WEB_URL");
    for (key, value) in extra {
        cmd.env(key, value);
    }
    cmd.output().expect("run paperlit")
}

fn run_ok(data: &Path, args: &[&str]) -> Output {
    let out = run(data, args);
    assert!(
        out.status.success(),
        "command {:?} failed: {}\n{}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).expect("valid json")
}

const GUO_MD: &str = "\
Fractional Gaussian Fields for Modeling and Rendering of
Spatially-Correlated Media

JIE GUO, Nanjing University

Abstract
We study fractional Gaussian fields.

https://doi.org/10.1145/3306346.3323031
";

const SEYB_MD: &str = "\
从微面元到参与介质：基于随机几何的光传输统一理论

DARIO SEYB, Dartmouth College, USA
EUGENE D'EON, NVIDIA, USA

图 1. 2024 年的示例。
";

fn pdf(title: &str, author: &str) -> Vec<u8> {
    format!(
        "%PDF-1.4\n1 0 obj << /Title ({title}) /Author ({author}) /CreationDate (D:20240101000000Z) >>\n%%EOF\n"
    )
    .into_bytes()
}

fn fixture() -> (TempDir, PathBuf, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let corpus = tmp.path().join("papers");
    let data = tmp.path().join("data");
    fs::create_dir_all(corpus.join("pdf/dup/sub")).unwrap();
    fs::create_dir_all(corpus.join("md")).unwrap();
    fs::create_dir_all(corpus.join("notes")).unwrap();

    fs::write(
        corpus.join("pdf/guo19-fractional-gaussian-fields.pdf"),
        pdf("Fractional Gaussian Fields", "Jie Guo"),
    )
    .unwrap();
    fs::write(
        corpus.join("pdf/seyb24-unified-theory.pdf"),
        pdf("From Microfacets to Participating Media", "Dario Seyb"),
    )
    .unwrap();
    let dup = pdf("Dont Splat your Gaussians", "Jorge Condor");
    fs::write(corpus.join("pdf/dup/donsplat.pdf"), &dup).unwrap();
    fs::write(corpus.join("pdf/dup/sub/donsplat.pdf"), &dup).unwrap();

    fs::write(
        corpus.join("md/guo19-fractional-gaussian-fields.md"),
        GUO_MD,
    )
    .unwrap();
    fs::write(
        corpus.join(
            "md/From microfacets to participating media A unified theory of light transport with stochastic geometry.md",
        ),
        SEYB_MD,
    )
    .unwrap();
    fs::write(
        corpus.join("notes/idea.md"),
        "---\ntitle: FGF reading notes\ndate: 2026-01-02\n---\n\nA note.\n",
    )
    .unwrap();
    (tmp, corpus, data)
}

#[test]
fn dry_run_has_no_side_effects_and_reports_counts() {
    let (_tmp, corpus, data) = fixture();
    let before: Vec<(PathBuf, u64, std::time::SystemTime)> = fs::read_dir(corpus.join("pdf"))
        .unwrap()
        .flatten()
        .chain(fs::read_dir(corpus.join("md")).unwrap().flatten())
        .map(|e| {
            let m = e.metadata().unwrap();
            (e.path(), m.len(), m.modified().unwrap())
        })
        .collect();

    let out = run_ok(
        &data,
        &["ingest", corpus.to_str().unwrap(), "--dry-run", "--json"],
    );
    let report = json(&out);
    assert_eq!(report["pdf_files"], 4);
    assert_eq!(report["md_files"], 2);
    assert_eq!(report["note_files"], 1);
    assert_eq!(report["works"], 4);
    assert_eq!(report["paper_works"], 3);
    assert_eq!(report["note_works"], 1);
    assert_eq!(report["new_files"], 7);
    assert_eq!(report["duplicates"].as_array().unwrap().len(), 1);
    assert!(!data.exists(), "dry-run created {}", data.display());

    let after: Vec<(PathBuf, u64, std::time::SystemTime)> = fs::read_dir(corpus.join("pdf"))
        .unwrap()
        .flatten()
        .chain(fs::read_dir(corpus.join("md")).unwrap().flatten())
        .map(|e| {
            let m = e.metadata().unwrap();
            (e.path(), m.len(), m.modified().unwrap())
        })
        .collect();
    assert_eq!(before, after, "dry-run changed corpus files");
}

#[test]
fn default_library_follows_data_dir_and_allows_root_override() {
    let (_tmp, corpus, data) = fixture();
    let library = data.join("library");
    fs::create_dir_all(library.join("md")).unwrap();
    fs::write(library.join("md/demo.md"), GUO_MD).unwrap();
    let args = ["ingest", "--dry-run", "--json"];
    let report = json(&run_ok(&data, &args));
    assert_eq!(report["corpus_root"], library.to_str().unwrap());
    assert_eq!(report["md_files"], 1);
    let overridden = run_env(
        &data,
        &args,
        &[("PAPERLIT_ROOT", corpus.display().to_string())],
    );
    assert_eq!(json(&overridden)["corpus_root"], corpus.to_str().unwrap());
    assert!(!data.join("catalog.db").exists());
}

#[test]
fn ingest_and_exact_queries() {
    let (_tmp, corpus, data) = fixture();
    run_ok(&data, &["init"]);
    let out = run_ok(
        &data,
        &["ingest", corpus.to_str().unwrap(), "--no-convert", "--json"],
    );
    let report = json(&out);
    assert_eq!(report["works"], 4);
    assert_eq!(report["new_files"], 7);

    // Alias / filename stem.
    let out = run_ok(&data, &["find", "seyb24", "--json"]);
    let hits = json(&out);
    assert_eq!(hits[0]["work_id"], "seyb2024mpm");
    assert!(hits[0]["match_reason"].as_str().unwrap().contains("alias"));

    // Multi-word FTS AND over author/title/year.
    let out = run_ok(&data, &["find", "Guo", "2019", "fractional", "--json"]);
    let hits = json(&out);
    assert_eq!(hits[0]["work_id"], "guo2019fgf");
    assert!(hits[0]["match_reason"]
        .as_str()
        .unwrap()
        .starts_with("fts:"));

    // DOI.
    let out = run_ok(&data, &["find", "10.1145/3306346.3323031", "--json"]);
    let hits = json(&out);
    assert_eq!(hits[0]["work_id"], "guo2019fgf");
    assert_eq!(hits[0]["match_reason"], "doi=10.1145/3306346.3323031");

    // No match is an explicit exit code 3.
    let out = run(&data, &["find", "does-not-exist-xyz"]);
    assert_eq!(out.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no local work"));

    // get paths and role filters.
    let out = run_ok(&data, &["get", "guo2019fgf", "--json"]);
    let got = json(&out);
    assert_eq!(got["paths"].as_array().unwrap().len(), 2);
    let out = run_ok(&data, &["get", "guo2019fgf", "--md", "--json"]);
    let got = json(&out);
    assert!(got["paths"][0].as_str().unwrap().ends_with(".md"));
    let out = run(&data, &["get", "guo2019fgf", "--note"]);
    assert_eq!(out.status.code(), Some(3));

    // Provenance label.
    let out = run_ok(&data, &["find", "seyb24"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("[LOCAL·curated]"));

    // Note-only work uses the note label.
    let out = run_ok(&data, &["find", "FGF", "reading", "--json"]);
    let hits = json(&out);
    assert_eq!(hits[0]["roles"][0], "note");
    let out = run_ok(&data, &["find", "FGF", "reading"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("[LOCAL·note]"));

    // Single-token search is exact/FTS by default, not embedding search.
    let out = run_ok(&data, &["search", "fractional", "--json"]);
    let hits = json(&out);
    assert_eq!(hits[0]["work_id"], "guo2019fgf");
    assert!(hits[0]["match_reason"]
        .as_str()
        .unwrap()
        .starts_with("fts:"));
    assert!(hits[0]["coverage"].is_null());
}

#[test]
fn ingest_is_idempotent() {
    let (_tmp, corpus, data) = fixture();
    run_ok(&data, &["init"]);
    run_ok(&data, &["ingest", corpus.to_str().unwrap(), "--no-convert"]);
    let out = run_ok(
        &data,
        &["ingest", corpus.to_str().unwrap(), "--no-convert", "--json"],
    );
    let report = json(&out);
    assert_eq!(report["new_works"], 0);
    assert_eq!(report["new_files"], 0);
    assert_eq!(report["updated_files"], 0);
    assert_eq!(report["unchanged_files"], 7);
}

#[test]
fn doctor_reports_missing_text_duplicates_and_orphans() {
    let (_tmp, corpus, data) = fixture();
    run_ok(&data, &["init"]);
    run_ok(&data, &["ingest", corpus.to_str().unwrap(), "--no-convert"]);

    let out = run_ok(&data, &["doctor", "--json"]);
    let doc = json(&out);
    assert_eq!(doc["ok"], true);
    assert_eq!(doc["missing_text"].as_array().unwrap().len(), 1);
    assert_eq!(doc["duplicate_hashes"].as_array().unwrap().len(), 1);
    assert_eq!(
        doc["duplicate_hashes"][0]["paths"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(doc["orphan_files"].as_array().unwrap().is_empty());

    // Delete a cataloged file and re-check.
    fs::remove_file(corpus.join("pdf/guo19-fractional-gaussian-fields.pdf")).unwrap();
    let out = run_ok(&data, &["doctor", "--json"]);
    let doc = json(&out);
    assert_eq!(doc["orphan_files"].as_array().unwrap().len(), 1);
}

#[test]
fn link_adds_alias_and_rejects_duplicate_doi() {
    let (_tmp, corpus, data) = fixture();
    run_ok(&data, &["init"]);
    run_ok(&data, &["ingest", corpus.to_str().unwrap(), "--no-convert"]);

    run_ok(&data, &["link", "seyb2024mpm", "--alias", "微面元统一理论"]);
    let out = run_ok(&data, &["find", "微面元统一理论", "--json"]);
    let hits = json(&out);
    assert_eq!(hits[0]["work_id"], "seyb2024mpm");

    let out = run(
        &data,
        &["link", "seyb2024mpm", "--doi", "10.1145/3306346.3323031"],
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("already belongs"));
}

#[test]
fn out_of_scope_commands_fail_explicitly() {
    let (_tmp, _corpus, data) = fixture();
    run_ok(&data, &["init"]);
    // `model fetch` needs network and is deferred to M6.
    let out = run(&data, &["model", "fetch", "--json"]);
    assert_eq!(out.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&out.stderr).contains("deferred"));
    // Semantic search before indexing is an explicit index error.
    let out = run(&data, &["search", "one-point", "scale"]);
    assert_eq!(out.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&out.stderr).contains("reindex --semantic"));
    // Promote needs an id.
    let out = run(&data, &["promote", "not-an-id"]);
    assert_eq!(out.status.code(), Some(2));
}

fn fake_pdf_helper(dir: &Path) -> PathBuf {
    let script = dir.join("pdf2md.sh");
    fs::write(
        &script,
        "#!/bin/sh\nprintf '## Page 1\\n\\n%s\\n' \"$(printf 'converted text %.0s' $(seq 1 40))\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
    }
    script
}

#[test]
fn markdown_history_preserves_originals_and_rejects_failed_switches() {
    let (tmp, corpus, data) = fixture();
    run_ok(&data, &["ingest", corpus.to_str().unwrap(), "--no-convert"]);
    let id = "guo2019fgf";
    let helper = fake_pdf_helper(tmp.path());
    let env = [("PAPERLIT_PDF2MD", helper.display().to_string())];
    let regen = || run_env(&data, &["regen-md", id, "--json"], &env);
    let restore = || run(&data, &["restore-md", id, "--json"]);
    let active = || {
        PathBuf::from(
            String::from_utf8(run_ok(&data, &["read", id, "--path"]).stdout)
                .unwrap()
                .trim(),
        )
    };
    let old = active();
    assert!(!restore().status.success());
    let db = rusqlite::Connection::open(data.join("catalog.db")).unwrap();
    db.execute("INSERT INTO chunks(chunk_id,file_id,work_id,ordinal,char_start,char_end,text)
                SELECT 'sample',file_id,work_id,0,0,1,'old' FROM files WHERE work_id=?1 AND role='md'",[id]).unwrap();
    let one = json(&regen());
    let first = active();
    assert_eq!(one["previous"], old.to_str().unwrap());
    assert_eq!(one["current"], first.to_str().unwrap());
    assert_eq!(
        json(&run_ok(&data, &["get", id, "--md", "--json"]))["paths"][0],
        one["current"]
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM chunks", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    let two = json(&regen());
    let second = active();
    assert_eq!(two["previous"], one["current"]);
    assert_ne!(first, second);
    fs::write(&helper, "#!/bin/sh\necho short\n").unwrap();
    assert!(!regen().status.success());
    fs::write(&helper, "#!/bin/sh\nexit 1\n").unwrap();
    assert!(!regen().status.success());
    assert_eq!(active(), second);
    let missing = first.with_extension("moved");
    fs::rename(&first, &missing).unwrap();
    assert!(!restore().status.success());
    assert_eq!(active(), second);
    fs::rename(&missing, &first).unwrap();
    assert_eq!(json(&restore())["can_restore"], true);
    assert_eq!(active(), first);
    assert_eq!(json(&restore())["can_restore"], false);
    assert_eq!(active(), old);
    assert!(first.is_file() && second.is_file());
    assert_eq!(fs::read_to_string(old).unwrap(), GUO_MD);
    assert!(!restore().status.success());
}

fn fake_curl_failure(dir: &Path) -> PathBuf {
    let script = dir.join("curl-fail.sh");
    fs::write(
        &script,
        "#!/bin/sh\necho 'network disabled in tests' >&2\nexit 1\n",
    )
    .unwrap();
    make_executable(&script);
    script
}

fn fake_curl_pdf(dir: &Path) -> PathBuf {
    let script = dir.join("curl-pdf.sh");
    fs::write(
        &script,
        r#"#!/bin/sh
out=""
prev=""
for arg in "$@"; do
  if [ "$prev" = "--output" ]; then out="$arg"; fi
  prev="$arg"
done
[ -n "$out" ] || { echo "missing --output" >&2; exit 1; }
printf '%%PDF-1.4\n' > "$out"
i=0
while [ "$i" -lt 120 ]; do
  printf '%% paperlit test padding padding padding\n' >> "$out"
  i=$((i + 1))
done
printf '%%%%EOF\n' >> "$out"
"#,
    )
    .unwrap();
    make_executable(&script);
    script
}

fn make_executable(script: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(script, perms).unwrap();
    }
}

#[test]
fn pdf_conversion_writes_derived_text_and_is_idempotent() {
    let (tmp, corpus, data) = fixture();
    let helper = fake_pdf_helper(tmp.path());
    let out = run_env(
        &data,
        &["ingest", corpus.to_str().unwrap(), "--json"],
        &[("PAPERLIT_PDF2MD", helper.to_string_lossy().into_owned())],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = json(&out);
    assert_eq!(report["converted"], 1, "only donsplat lacks md");
    assert_eq!(report["conversion_failures"], 0);
    assert_eq!(report["missing_text"].as_array().unwrap().len(), 0);

    let out = run_ok(&data, &["find", "donsplat", "--json"]);
    let work_id = json(&out)[0]["work_id"].as_str().unwrap().to_string();
    let out = run_ok(&data, &["get", &work_id, "--md", "--json"]);
    let got = json(&out);
    let md = got["paths"][0].as_str().unwrap();
    assert!(md.contains("/text/"), "{md}");
    let text = fs::read_to_string(md).unwrap();
    assert!(text.contains("## Page 1"));

    // Second ingest attaches the derived text instead of converting again.
    let out = run_env(
        &data,
        &["ingest", corpus.to_str().unwrap(), "--no-convert", "--json"],
        &[],
    );
    let report = json(&out);
    assert_eq!(report["converted"], 0);
    assert_eq!(report["new_files"], 0);
    assert_eq!(report["unchanged_files"], 8);
}

#[test]
fn write_md_writes_into_corpus_once() {
    let (tmp, corpus, data) = fixture();
    let helper = fake_pdf_helper(tmp.path());
    let out = run_env(
        &data,
        &["ingest", corpus.to_str().unwrap(), "--write-md", "--json"],
        &[("PAPERLIT_PDF2MD", helper.to_string_lossy().into_owned())],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let target = corpus.join("md/donsplat.md");
    assert!(target.is_file());
    let before = fs::read(&target).unwrap();
    // A second --write-md run must not overwrite the corpus file.
    let out = run_env(
        &data,
        &["ingest", corpus.to_str().unwrap(), "--write-md", "--json"],
        &[("PAPERLIT_PDF2MD", helper.to_string_lossy().into_owned())],
    );
    assert!(out.status.success());
    assert_eq!(fs::read(&target).unwrap(), before);
}

#[test]
fn semantic_search_when_model_and_ort_are_available() {
    let model_dir = std::env::var_os("PAPERLIT_MODEL_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| {
                PathBuf::from(h).join("shared/paperlit/models/multilingual-e5-base/2026-11-25")
            })
        })
        .filter(|p| p.join("model.onnx").is_file());
    let Some(model_dir) = model_dir else {
        eprintln!("skipping semantic test: model dir missing");
        return;
    };
    if std::env::var_os("ORT_DYLIB_PATH").is_none() {
        eprintln!("skipping semantic test: ORT_DYLIB_PATH missing");
        return;
    }
    let (_tmp, corpus, data) = fixture();
    run_ok(&data, &["init"]);
    run_ok(&data, &["ingest", corpus.to_str().unwrap(), "--no-convert"]);

    let out = run_env(
        &data,
        &[
            "model-info",
            "--model-dir",
            model_dir.to_str().unwrap(),
            "--json",
        ],
        &[],
    );
    let info = json(&out);
    assert_eq!(info["ok"], true);
    assert_eq!(info["dim"], 768);

    let out = run_env(
        &data,
        &[
            "reindex",
            "--semantic",
            "--model-dir",
            model_dir.to_str().unwrap(),
            "--json",
        ],
        &[],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = json(&out);
    assert!(report["semantic"]["chunks"].as_i64().unwrap() >= 2);

    let out = run_env(
        &data,
        &[
            "search",
            "fractional Gaussian fields",
            "--model-dir",
            model_dir.to_str().unwrap(),
            "--limit",
            "5",
            "--json",
        ],
        &[],
    );
    let hits = json(&out);
    assert_eq!(hits[0]["work_id"], "guo2019fgf");
    assert!(hits[0]["coverage"].as_f64().unwrap() > 0.0);
}

const FAKE_DISCOVER_JSON: &str = r#"[
  {
    "paperId": "2610.40113",
    "title": "Remote FGF Paper",
    "abstract": "A remote paper about fractional Gaussian fields.",
    "publicationDate": "2026-10-29T14:13:07.000Z",
    "votes": 3,
    "snippets": [{"snippet": "remote snippet"}]
  },
  {
    "paperId": "2609.18375",
    "title": "Another Remote Paper",
    "abstract": "Another abstract.",
    "publicationDate": "2026-09-16T09:31:19.000Z",
    "votes": 1,
    "snippets": []
  }
]"#;

struct FakeAlphaxiv {
    url: String,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

fn fake_alphaxiv(mode: &'static str) -> FakeAlphaxiv {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake alphaXiv server");
    let addr = listener.local_addr().expect("fake alphaXiv address");
    listener
        .set_nonblocking(true)
        .expect("nonblocking fake alphaXiv listener");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        while !stop_thread.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => serve_alphaxiv(stream, mode),
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    FakeAlphaxiv {
        url: format!("http://{addr}"),
        stop,
        handle: Some(handle),
    }
}

impl FakeAlphaxiv {
    fn env(&self) -> Vec<(&'static str, String)> {
        vec![
            ("ALPHAXIV_API_URL", self.url.clone()),
            ("ALPHAXIV_WEB_URL", self.url.clone()),
            ("OPENALEX_API_URL", self.url.clone()),
            ("OPENALEX_MAILTO", "test@example.org".into()),
            ("OPENALEX_API_KEY", "fixture-only".into()),
            ("BIORXIV_API_URL", self.url.clone()),
            ("PUBMED_API_URL", self.url.clone()),
            ("NCBI_EMAIL", "test@example.org".into()),
        ]
    }
}

impl Drop for FakeAlphaxiv {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn serve_alphaxiv(mut stream: TcpStream, mode: &str) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut head = Vec::new();
    let mut chunk = [0u8; 512];
    while !head.windows(4).any(|x| x == b"\r\n\r\n") && head.len() < 8192 {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => head.extend_from_slice(&chunk[..n]),
        }
    }
    let head = String::from_utf8_lossy(&head);
    let request_line = head.lines().next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let path = target
        .split(['?', '#'])
        .next()
        .unwrap_or(target)
        .trim_end_matches('/');
    let discover = path == "/search/v2/paper/discover/keyword"
        || path == "/search/v2/paper/discover/embedding";
    let (status, content_type, body) = if method != "GET" {
        (
            "404 Not Found",
            "text/plain; charset=utf-8",
            "not found".to_string(),
        )
    } else if discover {
        match mode {
            "empty" => ("200 OK", "application/json", "[]".to_string()),
            "http500" => (
                "500 Internal Server Error",
                "text/plain; charset=utf-8",
                "server error".to_string(),
            ),
            "badjson" => ("200 OK", "application/json", "not-json".to_string()),
            _ => ("200 OK", "application/json", FAKE_DISCOVER_JSON.to_string()),
        }
    } else if path.starts_with("/works")
        && target.contains("mailto=test%40example.org")
        && head
            .to_lowercase()
            .contains("authorization: bearer fixture-only")
    {
        let work = r#"{
            "id":"https://openalex.org/W123", "doi":"https://doi.org/10.1101/1234",
            "title":"Remote FGF Paper", "cited_by_count":42,
            "abstract_inverted_index":{"science":[1],"Open":[0]},
            "best_oa_location":{"pdf_url":"https://example.org/fixture.pdf"},
            "authorships":[{"author":{"display_name":"Alice Example"}}]
        }"#;
        let body = match path {
            "/works" if target.contains("S4306402567") && target.contains("authorships") => {
                format!(r#"{{"results":[{work}]}}"#)
            }
            "/works" => r#"{"results":[{"id":"https://openalex.org/W123","title":"Test"}]}"#.into(),
            "/works/W123" | "/works/doi:10.1101/1234" => work.into(),
            _ => "{}".into(),
        };
        ("200 OK", "application/json", body)
    } else if path == "/details/biorxiv/10.1101/1234/na/json" {
        ("200 OK", "application/json", r#"{"collection":[{"title":"First"},{"title":"Latest","authors":"A; B","version":"2","date":"2025-03-01"}]}"#.into())
    } else if path == "/esearch.fcgi" && target.contains("sort=relevance") {
        (
            "200 OK",
            "application/json",
            r#"{"esearchresult":{"idlist":["12345678"]}}"#.into(),
        )
    } else if path == "/efetch.fcgi"
        && target.contains("id=12345678")
        && target.contains("email=test%40example.org")
        && target.contains("tool=orx")
    {
        ("200 OK", "text/xml", r#"<PubmedArticleSet><PubmedArticle>
            <MedlineCitation><PMID>12345678</PMID><Article>
            <ArticleTitle>A <i>study</i></ArticleTitle>
            <Abstract><AbstractText Label="RESULTS">Example</AbstractText></Abstract>
            <ArticleDate><Year>2021</Year><Month>Sep</Month></ArticleDate></Article></MedlineCitation>
            <PubmedData><ArticleIdList><ArticleId IdType="doi">10.1234/test</ArticleId></ArticleIdList></PubmedData>
            </PubmedArticle></PubmedArticleSet>"#.into())
    } else if path == "/abs/2601.10001.md" {
        ("200 OK", "text/markdown", fake_paper_text("2601.10001"))
    } else if let Some(rest) = path.strip_prefix("/overview/") {
        let id = rest.strip_suffix(".md").unwrap_or(rest);
        if mode == "http500" {
            (
                "500 Internal Server Error",
                "text/plain; charset=utf-8",
                "server error".to_string(),
            )
        } else if id.is_empty() || id.contains('/') || mode == "fallback" {
            (
                "404 Not Found",
                "text/plain; charset=utf-8",
                "not found".to_string(),
            )
        } else {
            (
                "200 OK",
                "text/markdown; charset=utf-8",
                fake_paper_text(id),
            )
        }
    } else {
        (
            "404 Not Found",
            "text/plain; charset=utf-8",
            "not found".to_string(),
        )
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn fake_paper_text(id: &str) -> String {
    format!(
        "# Remote FGF Paper\nAlice Example, Bob Example\n2026-10-29 · 3 citations\nDOI: https://doi.org/10.9999/{id}\n\nRemote abstract about fractional Gaussian fields and correlated media.\n"
    )
}

#[test]
fn native_discovery_and_id_routes() {
    let (_tmp, _, data) = fixture();
    let server = fake_alphaxiv("fallback");
    let lookup = |q: &str, source: &str| {
        let out = run_env(
            &data,
            &["remote", q, "--source", source, "--limit", "1", "--json"],
            &server.env(),
        );
        assert!(
            out.status.success(),
            "{q}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let rows = json(&out);
        assert_eq!(rows.as_array().unwrap().len(), 1);
        rows[0].clone()
    };
    assert_eq!(
        lookup("unicode 中文", "embedding")["snippets"][0],
        "remote snippet"
    );
    assert_eq!(lookup("2601.10001", "keyword")["title"], "Remote FGF Paper");
    let missing = run_env(&data, &["remote", "2601.10002"], &server.env());
    assert_eq!(missing.status.code(), Some(3));
    assert_eq!(lookup("query", "openalex")["id"], "W123");
    let oa = lookup("openalex:10.1101/1234", "keyword");
    assert_eq!(oa["abstract"], "Open science");
    assert_eq!(oa["citations"], 42);
    assert_eq!(oa["authors"][0], "Alice Example");
    assert_eq!(
        lookup("query", "biorxiv")["provenance"],
        "remote:biorxiv:10.1101/1234"
    );
    assert_eq!(lookup("10.1101/1234", "keyword")["title"], "Latest");
    for (q, s) in [
        ("query", "pubmed"),
        ("pmid:12345678", "keyword"),
        ("12345678", "keyword"),
    ] {
        let pm = lookup(q, s);
        assert_eq!(pm["title"], "A study");
        assert_eq!(pm["published"], "2021-09");
        assert_eq!(pm["abstract"], "RESULTS: Example");
        assert_eq!(pm["doi"], "10.1234/test");
    }
    assert!(!data.exists());
}

#[test]
fn remote_search_is_read_only_and_labeled() {
    let (_tmp, _corpus, data) = fixture();
    let server = fake_alphaxiv("ok");
    let extra = server.env();
    let out = run_env(
        &data,
        &["remote", "fractional Gaussian fields", "--json"],
        &extra,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let results = json(&out);
    assert_eq!(results.as_array().unwrap().len(), 2);
    assert_eq!(results[0]["label"], "[REMOTE·alphaxiv]");
    assert_eq!(results[0]["provenance"], "remote:alphaxiv:2610.40113");
    assert_eq!(results[0]["year"], 2026);
    assert!(
        !data.exists(),
        "remote search must not create a catalog/data dir"
    );

    let out = run_env(&data, &["remote", "fractional Gaussian fields"], &extra);
    assert!(String::from_utf8_lossy(&out.stdout).contains("[REMOTE·alphaxiv]"));
}

#[test]
fn remote_empty_and_network_failure_are_distinguished() {
    let (_tmp, _corpus, data) = fixture();
    let empty = fake_alphaxiv("empty");
    let out = run_env(&data, &["remote", "nothing"], &empty.env());
    assert_eq!(out.status.code(), Some(3));

    let failing = fake_alphaxiv("http500");
    let out = run_env(&data, &["remote", "nothing"], &failing.env());
    assert_eq!(out.status.code(), Some(5));
    assert!(!String::from_utf8_lossy(&out.stderr).trim().is_empty());
}

#[test]
fn remote_bad_json_fails_with_exit_5() {
    let (_tmp, _corpus, data) = fixture();
    let server = fake_alphaxiv("badjson");
    let out = run_env(&data, &["remote", "nothing"], &server.env());
    assert_eq!(out.status.code(), Some(5));
    assert!(!String::from_utf8_lossy(&out.stderr).trim().is_empty());
}

#[cfg(unix)]
#[test]
fn home_manager_defaults_are_read_only_and_settings_override_them() {
    use std::os::unix::fs::symlink;
    let (tmp, _, data) = fixture();
    let dir = data.with_extension("config").join("paperlit");
    fs::create_dir_all(&dir).unwrap();
    let hm = tmp.path().join("hm");
    let defaults = "remote_source = 'pubmed'\n";
    fs::write(&hm, defaults).unwrap();
    let config = dir.join("config.toml");
    let settings = dir.join("settings.toml");
    symlink(&hm, &config).unwrap();
    let server = fake_alphaxiv("ok");
    let lookup = |env: &[(&str, String)]| {
        json(&run_env(&data, &["remote", "query", "--json"], env))[0]["source"].clone()
    };
    assert_eq!(lookup(&server.env()), "pubmed");
    assert!(!settings.exists());
    run_ok(&data, &["remote", "--default", "openalex"]);
    assert_eq!(lookup(&server.env()), "openalex");
    let mut env = server.env();
    env.push(("PAPERLIT_REMOTE_SOURCE", "keyword".into()));
    assert_eq!(lookup(&env), "alphaxiv");
    assert!(config.is_symlink());
    assert_eq!(
        fs::read_to_string(&settings).unwrap(),
        "remote_source = \"openalex\"\n"
    );
    fs::rename(&settings, dir.join("saved")).unwrap();
    symlink(&hm, &settings).unwrap();
    let out = run(&data, &["remote", "--default", "keyword"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("refusing to replace symlink"));
    assert!(settings.is_symlink());
    assert_eq!(fs::read_to_string(hm).unwrap(), defaults);
}

#[test]
fn remote_default_is_persistent_isolated_and_overridable() {
    let (tmp, _, data) = fixture();
    let server = fake_alphaxiv("ok");
    let cfg = tmp.path().join("config/paperlit/settings.toml");
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    let original = "# 检索偏好\npdf = ['open', '{path}']\n[[custom]]\nkey = 'x'\nlabel = 'app'\nargs = ['true']\n";
    fs::write(&cfg, original).unwrap();
    let mut env = server.env();
    env.push((
        "XDG_CONFIG_HOME",
        tmp.path().join("config").display().to_string(),
    ));
    let invoke = |args: &[&str]| run_env(&data, args, &env);
    let before = invoke(&["remote", "query", "--json"]);
    assert_eq!(json(&before)[0]["source"], "alphaxiv");
    assert_eq!(fs::read_to_string(&cfg).unwrap(), original);
    let set = invoke(&["remote", "--default", "openalex,pubmed,openalex", "--json"]);
    assert_eq!(json(&set)["remote_source"], "openalex,pubmed");
    let saved = fs::read_to_string(&cfg).unwrap();
    assert!(saved.ends_with(original));
    let both = invoke(&["remote", "query", "--json"]);
    assert_eq!(json(&both)[0]["source"], "openalex");
    assert_eq!(json(&both)[1]["source"], "pubmed");
    let one = invoke(&["remote", "query", "--source", "keyword", "--json"]);
    assert_eq!(json(&one)[0]["source"], "alphaxiv");
    // A saved discovery preference must not redirect an explicit paper ID.
    let id = invoke(&["remote", "pmid:12345678", "--json"]);
    assert_eq!(json(&id)[0]["source"], "pubmed");
    assert!(id.stderr.is_empty());
    for bad in ["all,cnki", "keyword,,pubmed", "unknown"] {
        assert_eq!(invoke(&["remote", "--default", bad]).status.code(), Some(2));
    }
    assert_eq!(fs::read_to_string(&cfg).unwrap(), saved);
    assert!(invoke(&["remote", "--default", "keyword"]).status.success());
    assert_eq!(
        fs::read_to_string(&cfg).unwrap(),
        format!("remote_source = \"keyword\"\n{original}")
    );
    assert!(!data.exists());
}

#[test]
fn parallel_search_keeps_successes_and_reports_failures() {
    let (tmp, _, data) = fixture();
    let server = fake_alphaxiv("http500");
    let mut env = server.env();
    // Do not launch Chromium or use the real network for --source all.
    env.push((
        "PAPERLIT_CNKI_PYTHON",
        tmp.path().join("missing").display().to_string(),
    ));
    let out = run_env(
        &data,
        &["remote", "query", "--source", "all", "--json"],
        &env,
    );
    assert!(out.status.success());
    let rows = json(&out);
    let providers: Vec<_> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["source"].as_str().unwrap())
        .collect();
    assert_eq!(providers, ["openalex", "biorxiv", "pubmed"]);
    let status = String::from_utf8(out.stderr).unwrap();
    assert!(status.contains("keyword: failed") && status.contains("cnki: failed"));
    assert!(status.contains("pubmed: 1 hits"));
    assert!(!status.contains("embedding:"));
    let failed = run_env(
        &data,
        &["remote", "query", "--source", "keyword,embedding"],
        &env,
    );
    assert_eq!(failed.status.code(), Some(5));
    let empty = fake_alphaxiv("empty");
    let out = run_env(
        &data,
        &["remote", "query", "--source", "keyword,embedding"],
        &empty.env(),
    );
    assert_eq!(out.status.code(), Some(3));
    assert!(!data.exists());
}

#[test]
fn parallel_requests_overlap_and_retain_late_matches_at_limit() {
    // Don't answer either request until BOTH connections exist. Serial code would time out.
    let (_, _, data) = fixture();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let serving = thread::spawn(move || {
        let start = std::time::Instant::now();
        let mut clients = Vec::new();
        while clients.len() < 2 && start.elapsed() < Duration::from_secs(5) {
            match listener.accept() {
                Ok((s, _)) => clients.push(s),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("{e}"),
            }
        }
        assert_eq!(clients.len(), 2);
        for stream in clients.into_iter().rev() {
            serve_alphaxiv(stream, "ok");
        }
    });
    let out = run_env(
        &data,
        &[
            "remote",
            "query",
            "--source",
            "keyword,embedding",
            "--limit",
            "1",
            "--json",
        ],
        &[("ALPHAXIV_API_URL", format!("http://{addr}"))],
    );
    serving.join().unwrap();
    let rows = json(&out);
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["matched_sources"][0]["strategy"], "keyword");
    assert_eq!(rows[0]["matched_sources"][1]["strategy"], "embedding");
}

#[test]
fn cnki_search_grab_and_explicit_promotion_keep_citation() {
    let (tmp, _, data) = fixture();
    let helper = tmp.path().join("cnki.sh");
    fs::write(&helper, r#"#!/bin/sh
record='{"id":"test.0123456789abcdef0123456789abcdef","title":"审判实践测试","venue":"测试期刊","authors":["张三","李四"],"published":"2026-12-01","keywords":["民事","审判"],"abstract":"摘要内容","volume":"9","doi":"10.1234/test","url":"https://test.cbpt.cnki.net/portal/journal/portal/client/paper/0123456789abcdef0123456789abcdef","pdf_url":"https://test.cbpt.cnki.net/example.pdf"}'
case "$3" in
  search) echo "[$record]" ;;
  detail) echo "$record" ;;
  citation) echo '{"issue":"12","pages":"161-178"}' ;;
  *) exit 5 ;;
esac
"#).unwrap();
    make_executable(&helper);
    let env = [
        ("PAPERLIT_CNKI_PYTHON", helper.display().to_string()),
        (
            "PAPERLIT_PDF2MD",
            fake_pdf_helper(tmp.path()).display().to_string(),
        ),
        (
            "PAPERLIT_CURL",
            fake_curl_pdf(tmp.path()).display().to_string(),
        ),
        (
            "PAPERLIT_GRAB_DIR",
            tmp.path().join("grab").display().to_string(),
        ),
    ];
    let invoke = |args: &[&str]| {
        let out = run_env(&data, args, &env);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        json(&out)
    };
    let hits = invoke(&["remote", "--source", "cnki", "审判", "--json"]);
    assert_eq!(hits[0]["label"], "[REMOTE·cnki]");
    let url = hits[0]["url"].as_str().unwrap();
    let key = format!("cnki:{}", hits[0]["id"].as_str().unwrap());
    let grabbed = invoke(&["grab", url, "--json"]);
    assert_eq!(grabbed["pages"], "161-178");
    assert!(!grabbed["abstract_only"].as_bool().unwrap());
    assert!(Path::new(grabbed["md"].as_str().unwrap()).exists());
    assert!(!data.join("catalog.db").exists());
    run_ok(&data, &["init"]);
    let work = invoke(&["promote", &key, "--json"]);
    assert_eq!(work["source"], "cnki");
    assert_eq!(work["source_id"], hits[0]["id"]);
    assert_eq!(work["source_url"], url);
    assert_eq!(work["origin"], format!("remote:{key}"));
    assert_eq!(work["status"], "remote-cache");
    for field in [
        "venue", "authors", "volume", "doi", "year", "abstract", "keywords",
    ] {
        assert_eq!(work[field], hits[0][field], "{field}");
    }
    assert_eq!(work["issue"], "12");
    assert_eq!(work["pages"], "161-178");
    assert_eq!(
        invoke(&["find", "审判实践测试", "--all", "--json"])[0]["source"],
        "cnki"
    );
}

#[test]
fn promote_then_curate_preserves_origin_and_labels() {
    let (tmp, _corpus, data) = fixture();
    let server = fake_alphaxiv("ok");
    let mut extra = server.env();
    extra.push((
        "PAPERLIT_CURL",
        fake_curl_failure(tmp.path()).to_string_lossy().into_owned(),
    ));
    run_ok(&data, &["init"]);

    let out = run_env(&data, &["promote", "alphaxiv:2610.40113", "--json"], &extra);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let work = json(&out);
    let work_id = work["work_id"].as_str().unwrap().to_string();
    assert_eq!(work["status"], "remote-cache");
    assert_eq!(work["origin"], "remote:alphaxiv:2610.40113");
    let path = work["files"][0]["path"].as_str().unwrap();
    assert!(Path::new(path).is_file());
    assert!(path.contains("/remote/alphaxiv/"));

    // Default find only sees curated works.
    let out = run(&data, &["find", "Remote FGF Paper"]);
    assert_eq!(out.status.code(), Some(3));
    let out = run_ok(&data, &["find", "Remote FGF Paper", "--all"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("[REMOTE·alphaxiv]"));

    // Promoted remote reports are Markdown and must be readable with --md.
    let out = run_ok(&data, &["get", &work_id, "--md", "--json"]);
    let got = json(&out);
    assert!(got["paths"][0].as_str().unwrap().ends_with("2610.40113.md"));

    // Hot path: promoted remote report is readable directly.
    let out = run_ok(&data, &["read", &work_id, "--path"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("2610.40113.md"));
    let out = run_ok(&data, &["read", &work_id, "--json"]);
    assert_eq!(json(&out)["role"], "remote-report");
    // Default resolution stays curated-first; --all sees remote-cache.
    let out = run(&data, &["read", "Remote FGF Paper", "--path"]);
    assert_eq!(out.status.code(), Some(3));
    let out = run_ok(&data, &["read", "Remote FGF Paper", "--all", "--path"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("2610.40113.md"));

    let out = run_ok(&data, &["curate", &work_id, "--json"]);
    let work = json(&out);
    assert_eq!(work["status"], "curated");
    assert_eq!(work["origin"], "remote:alphaxiv:2610.40113");

    let out = run_ok(&data, &["find", "Remote FGF Paper"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("[LOCAL·promoted]"));

    // Promoting again is idempotent and must not downgrade a curated work.
    let out = run_env(&data, &["promote", "alphaxiv:2610.40113", "--json"], &extra);
    let again = json(&out);
    assert_eq!(again["work_id"], work_id);
    assert_eq!(again["status"], "curated");
    assert_eq!(again["files"].as_array().unwrap().len(), 1);

    let out = run_ok(&data, &["stats", "--json"]);
    let stats = json(&out);
    assert!(stats["events"].as_i64().unwrap() >= 3);
}

#[test]
fn promote_downloads_pdf_and_converts_abstract_only_text() {
    let (tmp, _corpus, data) = fixture();
    let server = fake_alphaxiv("ok");
    let helper = fake_pdf_helper(tmp.path());
    let mut extra = server.env();
    extra.push((
        "PAPERLIT_CURL",
        fake_curl_pdf(tmp.path()).to_string_lossy().into_owned(),
    ));
    extra.push(("PAPERLIT_PDF2MD", helper.to_string_lossy().into_owned()));
    run_ok(&data, &["init"]);

    let out = run_env(&data, &["promote", "alphaxiv:2610.40113", "--json"], &extra);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let work = json(&out);
    let work_id = work["work_id"].as_str().unwrap().to_string();
    let files = work["files"].as_array().unwrap();
    assert_eq!(files.len(), 3, "pdf + converted md + remote report");
    let roles: Vec<&str> = files.iter().map(|f| f["role"].as_str().unwrap()).collect();
    assert!(roles.contains(&"pdf"));
    assert!(roles.contains(&"md"));
    assert!(roles.contains(&"remote-report"));

    // A promoted abstract is converted from the PDF, and the PDF is real.
    let out = run_ok(&data, &["read", &work_id, "--json"]);
    let read = json(&out);
    assert_eq!(read["role"], "md");
    assert!(read["text"].as_str().unwrap().contains("## Page 1"));

    let out = run_ok(&data, &["get", &work_id, "--pdf", "--json"]);
    let pdf_path = json(&out)["paths"][0].as_str().unwrap().to_string();
    assert!(pdf_path.ends_with(".pdf"));
    let bytes = fs::read(&pdf_path).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
}

#[test]
fn promote_curate_flag_and_failure() {
    let (tmp, _corpus, data) = fixture();
    let curl = (
        "PAPERLIT_CURL",
        fake_curl_failure(tmp.path()).to_string_lossy().into_owned(),
    );
    run_ok(&data, &["init"]);

    let ok = fake_alphaxiv("ok");
    let mut ok_extra = ok.env();
    ok_extra.push(curl.clone());
    let out = run_env(
        &data,
        &["promote", "openalex:W123", "--curate", "--json"],
        &ok_extra,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let work = json(&out);
    assert_eq!(work["status"], "curated");
    assert_eq!(work["origin"], "remote:openalex:W123");

    // Retry a missing PDF on an existing work without a stored OA link.
    let mut retry = ok.env();
    retry.push((
        "PAPERLIT_CURL",
        fake_curl_pdf(tmp.path()).to_string_lossy().into_owned(),
    ));
    retry.push(("PAPERLIT_PDF2MD", "/missing-fixture".into()));
    let again = run_env(&data, &["promote", "openalex:W123", "--json"], &retry);
    let updated = json(&again);
    assert_eq!(updated["work_id"], work["work_id"]);
    assert!(updated["files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["role"] == "pdf"));

    let failing = fake_alphaxiv("http500");
    let mut fail_extra = failing.env();
    fail_extra.push(curl);
    let out = run_env(
        &data,
        &["promote", "alphaxiv:9999.99999", "--json"],
        &fail_extra,
    );
    assert_eq!(out.status.code(), Some(5));
    let out = run(&data, &["find", "Remote FGF Paper", "--all"]);
    // Only the promoted work exists; the failed promote wrote nothing.
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn fetch_md_rebuilds_official_markdown_pull() {
    let (tmp, _corpus, data) = fixture();
    let server = fake_alphaxiv("ok");
    let curl_fail = fake_curl_failure(tmp.path());
    run_ok(&data, &["init"]);

    let mut missing_pdf = server.env();
    missing_pdf.push(("PAPERLIT_CURL", curl_fail.to_string_lossy().into_owned()));
    missing_pdf.push(("PAPERLIT_NO_BROWSER", "1".into()));
    let out = run_env(
        &data,
        &["promote", "openalex:W123", "--curate", "--json"],
        &missing_pdf,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let work = json(&out);
    let work_id = work["work_id"].as_str().unwrap().to_string();
    let report_path = PathBuf::from(
        work["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["role"] == "remote-report")
            .unwrap()["path"]
            .as_str()
            .unwrap(),
    );
    assert!(report_path.is_file());

    // Simulate deleting the official Markdown pull attachment record while the
    // file on disk is preserved (the attachment panel's delete semantics).
    {
        let db = rusqlite::Connection::open(data.join("catalog.db")).unwrap();
        db.execute(
            "DELETE FROM files WHERE work_id=?1 AND role='remote-report'",
            [&work_id],
        )
        .unwrap();
    }
    assert!(
        !json(&run_ok(&data, &["get", &work_id, "--json"]))["work"]["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["role"] == "remote-report")
    );

    let out = run_env(&data, &["fetch-md", &work_id, "--json"], &server.env());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rebuilt = json(&out);
    assert_eq!(rebuilt["work_id"], work_id);
    let files = rebuilt["files"].as_array().unwrap();
    assert_eq!(
        files
            .iter()
            .filter(|f| f["role"] == "remote-report")
            .count(),
        1
    );
    assert_eq!(
        files.iter().filter(|f| f["role"] == "pdf").count(),
        0,
        "rebuilding Markdown pull must not fetch PDF"
    );
    let report = files.iter().find(|f| f["role"] == "remote-report").unwrap();
    assert_eq!(report["path"], report_path.to_string_lossy().as_ref());
    assert!(fs::read_to_string(&report_path)
        .unwrap()
        .contains("Remote FGF Paper"));
    let db = rusqlite::Connection::open(data.join("catalog.db")).unwrap();
    let events: i64 = db
        .query_row(
            "SELECT count(*) FROM events WHERE action='fetch-md-pull' AND work_id=?1",
            [&work_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(events, 1);

    fs::write(&report_path, "previous report").unwrap();
    let refreshed = run_env(&data, &["fetch-md", &work_id, "--json"], &server.env());
    assert!(refreshed.status.success());
    let backup: String = db.query_row(
        "SELECT json_extract(detail_json, '$.previous') FROM events WHERE action='fetch-md-pull' AND json_extract(detail_json, '$.previous') IS NOT NULL",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(fs::read_to_string(backup).unwrap(), "previous report");
    assert!(fs::read_to_string(&report_path)
        .unwrap()
        .contains("Remote FGF Paper"));
    assert_eq!(json(&refreshed)["files"].as_array().unwrap().len(), 1);
}

#[test]
fn regen_md_auto_pulls_pdf_when_missing() {
    let (tmp, _corpus, data) = fixture();
    let server = fake_alphaxiv("ok");
    let curl_fail = fake_curl_failure(tmp.path());
    let helper = fake_pdf_helper(tmp.path());
    run_ok(&data, &["init"]);

    let mut missing_pdf = server.env();
    missing_pdf.push(("PAPERLIT_CURL", curl_fail.to_string_lossy().into_owned()));
    missing_pdf.push(("PAPERLIT_NO_BROWSER", "1".into()));
    let out = run_env(
        &data,
        &["promote", "openalex:W123", "--curate", "--json"],
        &missing_pdf,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let work = json(&out);
    let work_id = work["work_id"].as_str().unwrap().to_string();
    assert!(!work["files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["role"] == "pdf"));
    run_ok(
        &data,
        &["group", "add", "Keep", "--description", "preserved"],
    );
    run_ok(&data, &["group", "add-work", "Keep", &work_id]);

    let mut env = server.env();
    env.push((
        "PAPERLIT_CURL",
        fake_curl_pdf(tmp.path()).to_string_lossy().into_owned(),
    ));
    env.push(("PAPERLIT_PDF2MD", helper.to_string_lossy().into_owned()));
    let out = run_env(&data, &["regen-md", &work_id, "--json"], &env);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let changed = json(&out);
    assert_eq!(changed["work_id"], work_id);
    let current = PathBuf::from(changed["current"].as_str().unwrap());
    assert!(current.is_file());
    assert!(fs::read_to_string(&current)
        .unwrap()
        .contains("converted text"));
    let work = json(&run_ok(&data, &["get", &work_id, "--json"]))["work"].clone();
    let files = work["files"].as_array().unwrap();
    assert!(files.iter().any(|f| f["role"] == "pdf"));
    assert!(files
        .iter()
        .any(|f| f["role"] == "md" && f["text_quality"] == "regenerated"));
    assert!(files.iter().any(|f| f["role"] == "remote-report"));
    assert_eq!(work["groups"][0], "Keep");
    let count: i64 = rusqlite::Connection::open(data.join("catalog.db"))
        .unwrap()
        .query_row("SELECT count(*) FROM works", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

fn fake_browser_script(dir: &Path, ok: bool) -> (PathBuf, PathBuf) {
    let script = dir.join(if ok {
        "browser-ok.sh"
    } else {
        "browser-fail.sh"
    });
    let log = dir.join(if ok {
        "browser-ok.log"
    } else {
        "browser-fail.log"
    });
    let body = if ok {
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\ntarget=$(printf '%s' \"$1\" | sed -n 's/.*\"target\":\"\\([^\"]*\\)\".*/\\1/p')\n[ -n \"$target\" ] || exit 5\nprintf '%%PDF-1.4\\n' > \"$target\"\ni=0\nwhile [ \"$i\" -lt 160 ]; do printf '%% browser fallback padding padding padding\\n' >> \"$target\"; i=$((i+1)); done\nprintf '%%%%EOF\\n' >> \"$target\"\nprintf '{{\"ok\":true,\"target\":\"%s\"}}\\n' \"$target\"\n",
            log.display()
        )
    } else {
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\nprintf '{{\"ok\":false,\"code\":\"challenge\",\"message\":\"browser verification blocked\"}}\\n'\nexit 5\n",
            log.display()
        )
    };
    fs::write(&script, body).unwrap();
    make_executable(&script);
    (script, log)
}

fn fake_curl_pdf_tag(dir: &Path, name: &str, tag: &str) -> PathBuf {
    let script = dir.join(name);
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nout=\"\"\nprev=\"\"\nfor arg in \"$@\"; do\n  if [ \"$prev\" = \"--output\" ]; then out=\"$arg\"; fi\n  prev=\"$arg\"\ndone\n[ -n \"$out\" ] || exit 1\nprintf '%%PDF-1.4\\n%% {tag}\\n' > \"$out\"\ni=0\nwhile [ \"$i\" -lt 120 ]; do printf '%% padding padding padding\\n' >> \"$out\"; i=$((i+1)); done\nprintf '%%%%EOF\\n' >> \"$out\"\n"
        ),
    )
    .unwrap();
    make_executable(&script);
    script
}

#[test]
fn fetch_pdf_refetches_existing_work_with_browser_and_force() {
    let (tmp, _corpus, data) = fixture();
    let server = fake_alphaxiv("ok");
    let curl_fail = fake_curl_failure(tmp.path());
    let (browser_ok, browser_ok_log) = fake_browser_script(tmp.path(), true);
    let (browser_fail, browser_fail_log) = fake_browser_script(tmp.path(), false);
    run_ok(&data, &["init"]);

    let mut missing = server.env();
    missing.push(("PAPERLIT_CURL", curl_fail.to_string_lossy().into_owned()));
    missing.push(("PAPERLIT_NO_BROWSER", "1".into()));
    let out = run_env(
        &data,
        &["promote", "openalex:W123", "--curate", "--json"],
        &missing,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let work = json(&out);
    let work_id = work["work_id"].as_str().unwrap().to_string();
    let before_files = work["files"].as_array().unwrap().len();
    assert!(work["files"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f["role"] != "pdf"));
    let db_path = data.join("catalog.db");
    {
        let db = rusqlite::Connection::open(&db_path).unwrap();
        let status: String = db
            .query_row(
                "SELECT value FROM meta WHERE key=?1",
                [format!("pdf-status:{work_id}")],
                |r| r.get(0),
            )
            .unwrap();
        assert!(status.contains("\"code\":\"network\""));
    }
    run_ok(
        &data,
        &["group", "add", "Keep", "--description", "preserved"],
    );
    run_ok(&data, &["group", "add-work", "Keep", &work_id]);
    {
        let db = rusqlite::Connection::open(&db_path).unwrap();
        db.execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES(?1,?2)",
            rusqlite::params![format!("remark:{work_id}"), "保留备注"],
        )
        .unwrap();
    }
    let report_path = PathBuf::from(
        json(&run_ok(&data, &["get", &work_id, "--json"]))["work"]["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["role"] == "remote-report")
            .unwrap()["path"]
            .as_str()
            .unwrap(),
    );
    let report_before = fs::read(&report_path).unwrap();

    // Real Chrome is required for the generic PDF browser: missing or invalid
    // paths fail before the helper is started and record the reason.
    let mut missing_chrome = server.env();
    missing_chrome.push(("PAPERLIT_CURL", curl_fail.to_string_lossy().into_owned()));
    missing_chrome.push(("PAPERLIT_BROWSER_PYTHON", "/bin/sh".into()));
    missing_chrome.push((
        "PAPERLIT_BROWSER_SCRIPT",
        browser_fail.to_string_lossy().into_owned(),
    ));
    let out = run_env(&data, &["fetch-pdf", &work_id, "--json"], &missing_chrome);
    assert_eq!(out.status.code(), Some(5));
    let failed = json(&out);
    assert_eq!(failed["code"], "chrome-unconfigured");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("按 5 打开设置页"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!browser_fail_log.exists());

    let mut invalid_chrome = missing_chrome.clone();
    invalid_chrome.push(("PAPERLIT_CHROME_PATH", "/definitely/missing/chrome".into()));
    let out = run_env(&data, &["fetch-pdf", &work_id, "--json"], &invalid_chrome);
    assert_eq!(out.status.code(), Some(5));
    let failed = json(&out);
    assert_eq!(failed["code"], "chrome-missing");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("按 5 打开设置页"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!browser_fail_log.exists());

    // The Nix-managed system layer is used when the user layer is absent.
    let system_config = tmp.path().join("system-config.toml");
    fs::write(
        &system_config,
        "chrome_path = \"/bin/sh\"\nbrowser_timeout = 77\n",
    )
    .unwrap();
    let mut system_only = server.env();
    system_only.push(("PAPERLIT_CURL", curl_fail.to_string_lossy().into_owned()));
    system_only.push(("PAPERLIT_BROWSER_PYTHON", "/bin/sh".into()));
    system_only.push((
        "PAPERLIT_BROWSER_SCRIPT",
        browser_fail.to_string_lossy().into_owned(),
    ));
    system_only.push((
        "PAPERLIT_SYSTEM_CONFIG",
        system_config.display().to_string(),
    ));
    let out = run_env(&data, &["fetch-pdf", &work_id, "--json"], &system_only);
    assert_eq!(out.status.code(), Some(5));
    assert_eq!(json(&out)["code"], "challenge");
    let system_log = fs::read_to_string(&browser_fail_log).unwrap();
    assert!(
        system_log.contains("\"chrome_path\":\"/bin/sh\"") && system_log.contains("\"timeout\":77"),
        "{system_log}"
    );
    fs::remove_file(&browser_fail_log).unwrap();

    // A failing interactive verification persists its reason and does not
    // create a second work or alter attachments.
    let mut fail = server.env();
    fail.push(("PAPERLIT_CURL", curl_fail.to_string_lossy().into_owned()));
    fail.push(("PAPERLIT_BROWSER_PYTHON", "/bin/sh".into()));
    fail.push(("PAPERLIT_CHROME_PATH", "/bin/sh".into()));
    fail.push((
        "PAPERLIT_BROWSER_SCRIPT",
        browser_fail.to_string_lossy().into_owned(),
    ));
    let out = run_env(&data, &["fetch-pdf", &work_id, "--json"], &fail);
    assert_eq!(out.status.code(), Some(5));
    let failed = json(&out);
    assert_eq!(failed["code"], "challenge");
    assert!(fs::read_to_string(&browser_fail_log)
        .unwrap()
        .contains("https://example.org/fixture.pdf"));
    {
        let db = rusqlite::Connection::open(&db_path).unwrap();
        let status: String = db
            .query_row(
                "SELECT value FROM meta WHERE key=?1",
                [format!("pdf-status:{work_id}")],
                |r| r.get(0),
            )
            .unwrap();
        assert!(status.contains("\"code\":\"challenge\""));
    }
    let count: i64 = rusqlite::Connection::open(&db_path)
        .unwrap()
        .query_row("SELECT count(*) FROM works", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);

    // --no-browser never invokes the browser helper.
    let mut plain = server.env();
    plain.push(("PAPERLIT_CURL", curl_fail.to_string_lossy().into_owned()));
    plain.push(("PAPERLIT_BROWSER_PYTHON", "/bin/sh".into()));
    plain.push((
        "PAPERLIT_BROWSER_SCRIPT",
        browser_ok.to_string_lossy().into_owned(),
    ));
    let out = run_env(&data, &["fetch-pdf", &work_id, "--no-browser"], &plain);
    assert_eq!(out.status.code(), Some(5));
    assert!(!browser_ok_log.exists());

    // Successful fallback attaches a new PDF and Markdown to the same work,
    // clears the failure, and preserves report, group, and remark metadata.
    let helper = fake_pdf_helper(tmp.path());
    let fake_chrome = tmp.path().join("fake-chrome");
    fs::write(&fake_chrome, "#!/bin/sh\nexit 0\n").unwrap();
    make_executable(&fake_chrome);
    let layered_config = tmp.path().join("layered-config");
    fs::create_dir_all(layered_config.join("paperlit")).unwrap();
    fs::write(
        &system_config,
        "chrome_path = \"/definitely/missing/system-chrome\"\nbrowser_timeout = 99\n",
    )
    .unwrap();
    fs::write(
        layered_config.join("paperlit/settings.toml"),
        format!(
            "chrome_path = {:?}\nbrowser_timeout = 42\n",
            fake_chrome.to_string_lossy()
        ),
    )
    .unwrap();
    let mut ok = server.env();
    ok.push(("PAPERLIT_CURL", curl_fail.to_string_lossy().into_owned()));
    ok.push(("PAPERLIT_BROWSER_PYTHON", "/bin/sh".into()));
    ok.push((
        "PAPERLIT_BROWSER_SCRIPT",
        browser_ok.to_string_lossy().into_owned(),
    ));
    ok.push(("PAPERLIT_PDF2MD", helper.to_string_lossy().into_owned()));
    ok.push(("XDG_CONFIG_HOME", layered_config.display().to_string()));
    ok.push((
        "PAPERLIT_SYSTEM_CONFIG",
        system_config.display().to_string(),
    ));
    let fetched = run_env(&data, &["fetch-pdf", &work_id, "--json"], &ok);
    assert!(
        fetched.status.success(),
        "{}",
        String::from_utf8_lossy(&fetched.stderr)
    );
    let report = json(&fetched);
    assert_eq!(report["work_id"], work_id.as_str());
    let pdf = report["pdf"].as_str().unwrap();
    assert!(pdf.ends_with(".pdf") && Path::new(pdf).is_file());
    let current = report["current"].as_str().unwrap();
    assert!(current.ends_with(".md") && Path::new(current).is_file());
    let browser_log = fs::read_to_string(&browser_ok_log).unwrap();
    assert_eq!(browser_log.matches("example.org/fixture.pdf").count(), 1);
    assert!(
        browser_log.contains(&format!("\"chrome_path\":\"{}\"", fake_chrome.display())),
        "{browser_log}"
    );
    assert!(browser_log.contains("\"timeout\":42"), "{browser_log}");
    let got = json(&run_ok(&data, &["get", &work_id, "--json"]));
    assert_eq!(got["work"]["status"], "curated");
    assert_eq!(got["work"]["origin"], "remote:openalex:W123");
    let files = got["work"]["files"].as_array().unwrap();
    assert_eq!(files.len(), before_files + 2);
    assert_eq!(fs::read(&report_path).unwrap(), report_before);
    let keep = json(&run_ok(&data, &["group", "show", "Keep", "--json"]));
    assert!(keep["works"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w["work_id"] == work_id.as_str()));
    let remark: String = rusqlite::Connection::open(&db_path)
        .unwrap()
        .query_row(
            "SELECT value FROM meta WHERE key=?1",
            [format!("remark:{work_id}")],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(remark, "保留备注");
    let read = json(&run_ok(&data, &["read", &work_id, "--json"]));
    assert!(read["text"].as_str().unwrap().contains("## Page 1"));
    let status: Option<String> = rusqlite::Connection::open(&db_path)
        .unwrap()
        .query_row(
            "SELECT value FROM meta WHERE key=?1",
            [format!("pdf-status:{work_id}")],
            |r| r.get(0),
        )
        .ok();
    assert!(status.is_none());

    // Restore returns to the report; a later force fetch adds a new version
    // without deleting the older PDF or report.
    run_ok(&data, &["restore-md", &work_id]);
    let restored = run_ok(&data, &["read", &work_id, "--path"]);
    assert_eq!(
        String::from_utf8_lossy(&restored.stdout).trim(),
        report_path.to_string_lossy()
    );
    let out = run_env(&data, &["fetch-pdf", &work_id], &ok);
    assert_eq!(out.status.code(), Some(1), "existing PDF needs --force");
    let second = fake_curl_pdf_tag(tmp.path(), "curl-pdf-2.sh", "second-version");
    let second_helper = tmp.path().join("pdf2md-second.sh");
    fs::write(
        &second_helper,
        "#!/bin/sh\nprintf '## Page 1\\n\\n%s\\n' \"$(printf 'second converted text %.0s' $(seq 1 40))\"\n",
    )
    .unwrap();
    make_executable(&second_helper);
    let mut forced = ok;
    forced.retain(|(key, _)| !matches!(*key, "PAPERLIT_CURL" | "PAPERLIT_PDF2MD"));
    forced.push(("PAPERLIT_CURL", second.to_string_lossy().into_owned()));
    forced.push((
        "PAPERLIT_PDF2MD",
        second_helper.to_string_lossy().into_owned(),
    ));
    let out = run_env(
        &data,
        &["fetch-pdf", &work_id, "--force", "--json"],
        &forced,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let forced_report = json(&out);
    assert_ne!(forced_report["pdf"].as_str().unwrap(), pdf);
    assert!(Path::new(pdf).is_file());
    assert!(
        fs::read_to_string(forced_report["current"].as_str().unwrap())
            .unwrap()
            .contains("second converted text")
    );
    let pdfs: i64 = rusqlite::Connection::open(&db_path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM files WHERE work_id=?1 AND role='pdf'",
            [&work_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pdfs, 2);

    // Re-downloading identical bytes must not add another PDF attachment.
    let out = run_env(
        &data,
        &["fetch-pdf", &work_id, "--force", "--json"],
        &forced,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let pdfs: i64 = rusqlite::Connection::open(&db_path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM files WHERE work_id=?1 AND role='pdf'",
            [&work_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pdfs, 2);
    assert_eq!(
        rusqlite::Connection::open(&db_path)
            .unwrap()
            .query_row("SELECT count(*) FROM works", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn read_hot_path_resolves_markdown_and_notes() {
    let (_tmp, corpus, data) = fixture();
    run_ok(&data, &["init"]);
    run_ok(&data, &["ingest", corpus.to_str().unwrap(), "--no-convert"]);

    // work_id / title / FTS query -> full text path
    let out = run_ok(&data, &["read", "seyb24", "--path"]);
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(path.ends_with(".md"));
    assert!(path.contains("From microfacets"));

    let out = run_ok(&data, &["read", "Guo 2019 fractional", "--json"]);
    let read = json(&out);
    assert_eq!(read["work_id"], "guo2019fgf");
    assert_eq!(read["role"], "md");
    assert!(read["text"]
        .as_str()
        .unwrap()
        .contains("Fractional Gaussian"));

    // note-only work: default falls back to the note
    let out = run_ok(&data, &["read", "FGF reading", "--json"]);
    let read = json(&out);
    assert_eq!(read["role"], "note");
    assert!(read["text"].as_str().unwrap().contains("A note."));

    // explicit --note on a paper without notes is a clear not-found
    let out = run(&data, &["read", "Guo 2019 fractional", "--note"]);
    assert_eq!(out.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&out.stderr).contains("has no note"));
}

#[test]
fn groups_are_an_organisational_layer() {
    let (tmp, corpus, data) = fixture();
    run_ok(&data, &["init"]);
    run_ok(&data, &["ingest", corpus.to_str().unwrap(), "--no-convert"]);

    let out = run_ok(
        &data,
        &[
            "group",
            "add",
            "FGF",
            "--description",
            "Fractional Gaussian fields reading",
            "--json",
        ],
    );
    let group = json(&out);
    let group_id = group["group_id"].as_str().unwrap().to_string();
    assert_eq!(group["name"], "FGF");
    assert_eq!(group["description"], "Fractional Gaussian fields reading");
    assert_eq!(group["work_count"], 0);

    // Names are unique (case-insensitive) and must have a description.
    let out = run(
        &data,
        &["group", "add", "fgf", "--description", "dup", "--json"],
    );
    assert_eq!(out.status.code(), Some(1));
    let out = run(&data, &["group", "add", "empty", "--description", " "]);
    assert_eq!(out.status.code(), Some(2));

    let out = run_ok(&data, &["group", "add-work", "FGF", "guo2019fgf", "--json"]);
    assert_eq!(json(&out)["changed"], true);
    // Idempotent.
    let out = run_ok(&data, &["group", "add-work", "FGF", "guo2019fgf", "--json"]);
    assert_eq!(json(&out)["changed"], false);

    let out = run_ok(&data, &["group", "show", "FGF", "--json"]);
    let detail = json(&out);
    assert_eq!(detail["group_id"], group_id.as_str());
    assert_eq!(detail["works"].as_array().unwrap().len(), 1);
    assert_eq!(detail["works"][0]["work_id"], "guo2019fgf");

    // Group membership shows up on the work, but does not change status/origin.
    let out = run_ok(&data, &["get", "guo2019fgf", "--json"]);
    let got = json(&out);
    assert_eq!(got["work"]["groups"][0], "FGF");
    assert_eq!(got["work"]["status"], "curated");
    assert_eq!(got["work"]["origin"], "local");

    // Unknown work / group are explicit errors.
    let out = run(&data, &["group", "add-work", "FGF", "nope"]);
    assert_eq!(out.status.code(), Some(3));
    let out = run(&data, &["group", "show", "nope"]);
    assert_eq!(out.status.code(), Some(3));

    let out = run_ok(&data, &["group", "list", "--json"]);
    let all = json(&out);
    assert_eq!(all.as_array().unwrap().len(), 1);
    assert_eq!(all[0]["work_count"], 1);

    let out = run_ok(
        &data,
        &["group", "remove-work", "FGF", "guo2019fgf", "--json"],
    );
    assert_eq!(json(&out)["changed"], true);
    let out = run_ok(&data, &["group", "show", "FGF", "--json"]);
    assert!(json(&out)["works"].as_array().unwrap().is_empty());

    // Removing a group keeps the work.
    let out = run_ok(&data, &["group", "rm", "FGF", "--json"]);
    assert_eq!(json(&out)["name"], "FGF");
    let out = run_ok(&data, &["group", "list", "--json"]);
    assert!(json(&out).as_array().unwrap().is_empty());
    let out = run_ok(&data, &["get", "guo2019fgf", "--json"]);
    assert!(json(&out)["work"]["groups"].as_array().unwrap().is_empty());
    let out = run_ok(&data, &["stats", "--json"]);
    assert!(json(&out)["events"].as_i64().unwrap() >= 4);
    let _ = tmp;
}

#[test]
fn grab_writes_a_plain_directory_and_never_the_catalog() {
    let (tmp, _corpus, data) = fixture();
    let server = fake_alphaxiv("ok");
    let helper = fake_pdf_helper(tmp.path());
    let dest = tmp.path().join("grab");
    let mut extra = server.env();
    extra.push((
        "PAPERLIT_CURL",
        fake_curl_pdf(tmp.path()).to_string_lossy().into_owned(),
    ));
    extra.push(("PAPERLIT_PDF2MD", helper.to_string_lossy().into_owned()));

    // No `init`: grab must work without a catalog.
    let out = run_env(
        &data,
        &[
            "grab",
            "alphaxiv:2610.40113",
            "--dest",
            dest.to_str().unwrap(),
            "--json",
        ],
        &extra,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let grabbed = json(&out);
    assert_eq!(grabbed["source"], "alphaxiv");
    assert_eq!(grabbed["id"], "2610.40113");
    assert_eq!(grabbed["title"], "Remote FGF Paper");
    assert_eq!(grabbed["label"], "[REMOTE·alphaxiv]");
    assert_eq!(grabbed["origin"], "remote:alphaxiv:2610.40113");

    let dir = dest.join("alphaxiv/2610.40113");
    assert_eq!(grabbed["dir"], dir.to_str().unwrap());
    assert!(dir.join("report.md").is_file());
    assert!(dir.join("paper.pdf").is_file());
    assert!(dir.join("paper.md").is_file());
    assert!(fs::read(dir.join("paper.pdf"))
        .unwrap()
        .starts_with(b"%PDF"));
    let md = fs::read_to_string(dir.join("paper.md")).unwrap();
    assert!(md.contains("## Page 1"));
    let report = fs::read_to_string(dir.join("report.md")).unwrap();
    assert!(report.contains("origin: remote:alphaxiv:2610.40113"));

    // grab is catalog-free: no DB, no events, nothing under remote/.
    assert!(!data.join("catalog.db").exists());
    assert!(!data.join("remote").exists());
    let out = run(&data, &["find", "Remote FGF Paper", "--all"]);
    assert_eq!(
        out.status.code(),
        Some(4),
        "catalog must not be initialized"
    );

    // Re-running reuses the directory instead of failing on existing files.
    let out = run_env(
        &data,
        &[
            "grab",
            "alphaxiv:2610.40113",
            "--dest",
            dest.to_str().unwrap(),
            "--json",
        ],
        &extra,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(json(&out)["md"].as_str().unwrap().ends_with("paper.md"));

    // Degraded path: closed-access PDF -> report.md only, no fake full text.
    let dest2 = tmp.path().join("grab-nopdf");
    let mut no_pdf = server.env();
    no_pdf.push((
        "PAPERLIT_CURL",
        fake_curl_failure(tmp.path()).to_string_lossy().into_owned(),
    ));
    let out = run_env(
        &data,
        &[
            "grab",
            "alphaxiv:2610.40113",
            "--dest",
            dest2.to_str().unwrap(),
            "--json",
        ],
        &no_pdf,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let grabbed = json(&out);
    assert!(grabbed["pdf"].is_null());
    assert!(grabbed["md"].is_null());
    assert_eq!(grabbed["text_quality"], "abstract-only");
    assert!(dest2.join("alphaxiv/2610.40113/report.md").is_file());

    // A bad id is a usage error.
    let out = run_env(&data, &["grab", "not an id"], &extra);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn link_title_replaces_extracted_title_and_keeps_old_alias() {
    let (_tmp, corpus, data) = fixture();
    run_ok(&data, &["init"]);
    run_ok(&data, &["ingest", corpus.to_str().unwrap(), "--no-convert"]);

    let out = run_ok(
        &data,
        &[
            "link",
            "guo2019fgf",
            "--title",
            "VFOM-GS: Volumetric Fourier Opacity Maps",
            "--json",
        ],
    );
    let work = json(&out);
    assert_eq!(work["title"], "VFOM-GS: Volumetric Fourier Opacity Maps");

    // New title is searchable and displayed.
    let out = run_ok(&data, &["find", "VFOM-GS", "--json"]);
    assert_eq!(
        json(&out)[0]["title"],
        "VFOM-GS: Volumetric Fourier Opacity Maps"
    );
    let out = run_ok(&data, &["get", "guo2019fgf", "--json"]);
    assert_eq!(
        json(&out)["work"]["title"],
        "VFOM-GS: Volumetric Fourier Opacity Maps"
    );

    // The old title survives as `title-old`, so nothing becomes unfindable.
    let out = run_ok(&data, &["find", "Fractional Gaussian", "--json"]);
    assert_eq!(json(&out)[0]["work_id"], "guo2019fgf");

    // group show prints the corrected title.
    run_ok(
        &data,
        &["group", "add", "FGF", "--description", "fgf reading"],
    );
    run_ok(&data, &["group", "add-work", "FGF", "guo2019fgf"]);
    let out = run_ok(&data, &["group", "show", "FGF", "--json"]);
    assert_eq!(
        json(&out)["works"][0]["title"],
        "VFOM-GS: Volumetric Fourier Opacity Maps"
    );

    // Empty titles are rejected.
    let out = run(&data, &["link", "guo2019fgf", "--title", "  "]);
    assert_eq!(out.status.code(), Some(1));
}

fn fake_curl_resume(dir: &Path, log: &Path, mode: &str) -> PathBuf {
    let script = dir.join(format!("curl-{mode}.sh"));
    let body = format!(
        r#"#!/bin/sh
out=""
prev=""
resume=0
for arg in "$@"; do
  if [ "$arg" = "-C" ]; then resume=1; fi
  if [ "$prev" = "--output" ]; then out="$arg"; fi
  prev="$arg"
done
[ -n "$out" ] || {{ echo "missing --output" >&2; exit 1; }}
echo "$*" >> "{log}"
if [ "{mode}" = "norange" ] && [ "$resume" = "1" ]; then
  echo "server does not support ranges" >&2
  exit 33
fi
if [ "{mode}" = "append" ] && [ "$resume" = "0" ]; then
  echo "expected -C - for a partial download" >&2
  exit 1
fi
if [ "$resume" = "1" ]; then
  printf '%% paperlit resumed padding padding padding\n' >> "$out"
else
  printf '%%PDF-1.4\n' > "$out"
fi
i=0
while [ "$i" -lt 120 ]; do
  printf '%% more padding padding\n' >> "$out"
  i=$((i + 1))
done
"#,
        log = log.display(),
        mode = mode
    );
    fs::write(&script, body).unwrap();
    make_executable(&script);
    script
}

fn grab_with_resume(tmp: &Path, data: &Path, dest: &Path, mode: &str) -> (PathBuf, PathBuf) {
    let dir = dest.join("alphaxiv/2610.40113");
    fs::create_dir_all(&dir).unwrap();
    let mut partial = b"%PDF-1.4\n".to_vec();
    partial.extend(std::iter::repeat(b'x').take(700));
    fs::write(dir.join("paper.pdf.part"), partial).unwrap();
    let log = tmp.join(format!("curl-{mode}.log"));
    let curl = fake_curl_resume(tmp, &log, mode);
    let server = fake_alphaxiv("ok");
    let mut extra = server.env();
    extra.push(("PAPERLIT_CURL", curl.to_string_lossy().into_owned()));
    extra.push((
        "PAPERLIT_PDF2MD",
        fake_pdf_helper(tmp).to_string_lossy().into_owned(),
    ));
    let out = run_env(
        data,
        &[
            "grab",
            "alphaxiv:2610.40113",
            "--dest",
            dest.to_str().unwrap(),
            "--json",
        ],
        &extra,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    (dir, log)
}

#[test]
fn grab_resumes_partial_pdf_downloads() {
    let (tmp, _corpus, data) = fixture();
    let dest = tmp.path().join("grab-resume");
    let (dir, log) = grab_with_resume(tmp.path(), &data, &dest, "append");
    let pdf = fs::read(dir.join("paper.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
    assert!(pdf.len() > 1000);
    assert!(
        !dir.join("paper.pdf.part").exists(),
        "partial must be renamed"
    );
    let args = fs::read_to_string(log).unwrap();
    assert!(args.contains("-C -"), "resume flag missing: {args}");
}

#[test]
fn grab_restarts_when_server_ignores_ranges() {
    let (tmp, _corpus, data) = fixture();
    let dest = tmp.path().join("grab-norange");
    let (dir, _log) = grab_with_resume(tmp.path(), &data, &dest, "norange");
    let pdf = fs::read(dir.join("paper.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
    assert!(pdf.len() > 1000);
}
