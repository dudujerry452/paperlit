//! SQLite schema (version 3).
//!
//! Tables follow REQUIREMENTS.md section 9.  `chunks` and `tags` are created
//! now so M3 can add semantics without a breaking migration.  Version 2 adds
//! the `groups` / `work_groups` tables (FR-GROUP).

pub const SCHEMA_VERSION: i64 = 3;

// Preserve the immutable origin, including colons inside the source-specific ID.
// Local imports have no provider ID. Old catalogs did not store landing URLs.
pub const SOURCES_SQL: &str = r#"
ALTER TABLE works ADD COLUMN source TEXT NOT NULL DEFAULT 'local';
ALTER TABLE works ADD COLUMN source_id TEXT;
ALTER TABLE works ADD COLUMN source_url TEXT;
ALTER TABLE works ADD COLUMN volume TEXT;
ALTER TABLE works ADD COLUMN issue TEXT;
ALTER TABLE works ADD COLUMN pages TEXT;
ALTER TABLE works ADD COLUMN keywords TEXT NOT NULL DEFAULT '[]';
UPDATE works SET
    source = substr(origin, 8, instr(substr(origin, 8), ':') - 1),
    source_id = substr(origin, 8 + instr(substr(origin, 8), ':'))
WHERE origin LIKE 'remote:%:%';
CREATE INDEX ix_works_source ON works(source, source_id);
"#;

/// Version 1 -> 2 additions (idempotent, so a fresh v1 catalog also gets them).
pub const GROUPS_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS groups (
    group_id    TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    name_norm   TEXT NOT NULL,
    description TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS ux_groups_name ON groups(name_norm);

CREATE TABLE IF NOT EXISTS work_groups (
    work_id  TEXT NOT NULL REFERENCES works(work_id) ON DELETE CASCADE,
    group_id TEXT NOT NULL REFERENCES groups(group_id) ON DELETE CASCADE,
    added_at INTEGER NOT NULL,
    PRIMARY KEY (work_id, group_id)
);
CREATE INDEX IF NOT EXISTS ix_work_groups_group ON work_groups(group_id);
"#;

pub const CREATE_SQL: &str = r#"
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS works (
    work_id     TEXT PRIMARY KEY,
    kind        TEXT NOT NULL CHECK (kind IN ('paper','note')),
    title       TEXT NOT NULL,
    title_norm  TEXT NOT NULL DEFAULT '',
    year        INTEGER,
    venue       TEXT,
    doi         TEXT,
    doi_norm    TEXT,
    arxiv_id    TEXT,
    arxiv_norm  TEXT,
    openalex_id TEXT,
    abstract    TEXT,
    status      TEXT NOT NULL DEFAULT 'curated'
                CHECK (status IN ('stub','curated','remote-cache','archived')),
    origin      TEXT NOT NULL DEFAULT 'local',
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    curated_at  INTEGER
);

CREATE UNIQUE INDEX IF NOT EXISTS ux_works_doi
    ON works(doi_norm) WHERE doi_norm IS NOT NULL AND doi_norm <> '';
CREATE UNIQUE INDEX IF NOT EXISTS ux_works_arxiv
    ON works(arxiv_norm) WHERE arxiv_norm IS NOT NULL AND arxiv_norm <> '';
CREATE INDEX IF NOT EXISTS ix_works_status ON works(status);
CREATE INDEX IF NOT EXISTS ix_works_kind ON works(kind);

CREATE TABLE IF NOT EXISTS authors (
    work_id   TEXT NOT NULL REFERENCES works(work_id) ON DELETE CASCADE,
    position  INTEGER NOT NULL,
    name      TEXT NOT NULL,
    name_norm TEXT NOT NULL,
    PRIMARY KEY (work_id, position)
);

CREATE TABLE IF NOT EXISTS aliases (
    work_id    TEXT NOT NULL REFERENCES works(work_id) ON DELETE CASCADE,
    alias      TEXT NOT NULL,
    alias_norm TEXT NOT NULL,
    kind       TEXT NOT NULL DEFAULT 'alias',
    PRIMARY KEY (work_id, alias_norm, kind)
);
CREATE INDEX IF NOT EXISTS ix_aliases_norm ON aliases(alias_norm);

CREATE TABLE IF NOT EXISTS files (
    file_id      TEXT PRIMARY KEY,
    work_id      TEXT NOT NULL REFERENCES works(work_id) ON DELETE CASCADE,
    role         TEXT NOT NULL
                 CHECK (role IN ('pdf','md','note','figure','remote-report')),
    path         TEXT NOT NULL UNIQUE,
    sha256       TEXT NOT NULL,
    bytes        INTEGER NOT NULL,
    pages        INTEGER,
    text_status  TEXT NOT NULL DEFAULT 'missing'
                 CHECK (text_status IN ('available','missing','low_quality')),
    text_quality TEXT,
    version      INTEGER NOT NULL DEFAULT 1,
    added_at     INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS ix_files_work ON files(work_id);
CREATE INDEX IF NOT EXISTS ix_files_sha ON files(sha256);

CREATE TABLE IF NOT EXISTS chunks (
    chunk_id   TEXT PRIMARY KEY,
    file_id    TEXT NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    work_id    TEXT NOT NULL REFERENCES works(work_id) ON DELETE CASCADE,
    ordinal    INTEGER NOT NULL,
    page       INTEGER,
    char_start INTEGER NOT NULL,
    char_end   INTEGER NOT NULL,
    text       TEXT NOT NULL,
    vector     BLOB,
    dim        INTEGER,
    model_id   TEXT
);
CREATE INDEX IF NOT EXISTS ix_chunks_work ON chunks(work_id);

CREATE TABLE IF NOT EXISTS tags (
    work_id TEXT NOT NULL REFERENCES works(work_id) ON DELETE CASCADE,
    tag     TEXT NOT NULL,
    PRIMARY KEY (work_id, tag)
);

CREATE TABLE IF NOT EXISTS events (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    ts          INTEGER NOT NULL,
    action      TEXT NOT NULL,
    work_id     TEXT,
    detail_json TEXT
);

CREATE VIRTUAL TABLE IF NOT EXISTS works_fts USING fts5(
    work_id UNINDEXED,
    title,
    authors,
    aliases,
    year,
    tokenize = 'unicode61 remove_diacritics 2'
);
"#;
