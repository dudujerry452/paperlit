//! Metadata for the selected work, not the contents of its attachments.
use super::{Key, Location, Row};
use crate::{
    config::Config,
    db,
    maintenance::insert_alias,
    metadata::slug_for_id,
    model::{Kind, Work},
    text::normalize,
};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, TransactionBehavior};
use serde_json::json;

const STALE: &str = "文献已变动，请按 Esc 后按 R 刷新";

pub(super) fn selected(cfg: &Config, row: &Row) -> Result<Work> {
    ensure!(
        row.location != Location::Remote,
        "远端搜索结果不能直接编辑或删除"
    );
    let conn = db::open_optional_readonly(&cfg.db_path())?.context(STALE)?;
    let work = db::load_work(&conn, &row.id)?.context(STALE)?;
    let expected = if row.location == Location::Cache {
        "remote-cache"
    } else {
        "curated"
    };
    ensure!(
        work.status == expected && work.title == row.title && work.year == row.year,
        STALE
    );
    Ok(work)
}

// A cached work could have been curated in another terminal while the user
// was reading the confirmation. Never act on a changed target.
fn check_current(conn: &Connection, old: &Work) -> Result<()> {
    let now = db::load_work(conn, &old.work_id)?.context(STALE)?;
    ensure!(
        now.status == old.status
            && now.kind == old.kind
            && now.title == old.title
            && now.year == old.year
            && now.authors == old.authors
            && now.files == old.files,
        STALE
    );
    Ok(())
}

pub(super) struct Form {
    pub original: Option<Work>,
    pub fields: [String; 3],
    pub kind: Kind,
    pub active: usize,
    pub cursor: usize,
}

impl Form {
    pub fn new(original: Option<Work>) -> Result<Self> {
        let mut fields: [String; 3] = Default::default();
        let mut kind = Kind::Note;
        if let Some(work) = &original {
            ensure!(work.status == "curated", "远端缓存不能编辑，请先按 i 入库");
            fields = [
                work.title.clone(),
                work.authors.join("; "),
                work.year.map(|y| y.to_string()).unwrap_or_default(),
            ];
            kind = work.kind;
        }
        Ok(Self {
            original,
            cursor: fields[0].len(),
            fields,
            kind,
            active: 0,
        })
    }

    pub fn input(&mut self, key: Key) {
        if matches!(key, Key::Tab | Key::BackTab | Key::Up | Key::Down) {
            let count = if self.original.is_some() { 3 } else { 4 };
            let step = if matches!(key, Key::Up | Key::BackTab) {
                count - 1
            } else {
                1
            };
            self.active = (self.active + step) % count;
            self.cursor = self.fields.get(self.active).map_or(0, String::len);
            return;
        }
        let Some(value) = self.fields.get_mut(self.active) else {
            if matches!(key, Key::Left | Key::Right | Key::Char(' ')) {
                self.kind = match self.kind {
                    Kind::Note => Kind::Paper,
                    Kind::Paper => Kind::Note,
                };
            }
            return;
        };
        super::edit_line(value, &mut self.cursor, key);
    }

    pub fn save(&self, cfg: &Config) -> Result<String> {
        let [title, authors, year] = self.fields.each_ref().map(|s| s.trim());
        ensure!(!title.is_empty(), "标题不能为空");
        let year = if year.is_empty() {
            None
        } else {
            ensure!(
                year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()) && year != "0000",
                "年份请填写四位数字或留空"
            );
            Some(year.parse::<i64>()?)
        };
        let authors_changed = self
            .original
            .as_ref()
            .is_none_or(|w| self.fields[1] != w.authors.join("; "));
        let mut conn = if self.original.is_some() {
            db::open_optional_rw_migrated(&cfg.db_path())?.context(STALE)?
        } else {
            db::open_or_create(&cfg.db_path())?
        };
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ts = db::now();
        let (id, action) = if let Some(old) = &self.original {
            ensure!(old.status == "curated", "只能编辑本地文献");
            check_current(&tx, old)?;
            if !authors_changed && title == old.title && year == old.year {
                return Ok(old.work_id.clone());
            }
            tx.execute(
                "UPDATE works SET title=?2, title_norm=?3, year=?4, updated_at=?5 WHERE work_id=?1",
                params![old.work_id, title, normalize(title), year, ts],
            )?;
            if title != old.title {
                insert_alias(&tx, &old.work_id, &old.title, "title-old")?;
            }
            // An explicit edit wins over extracted metadata on later scans.
            tx.execute(
                "INSERT OR IGNORE INTO meta(key,value) VALUES ('manual-metadata:' || ?1,'1')",
                [&old.work_id],
            )?;
            (old.work_id.clone(), "edit-work")
        } else {
            let base = format!("{}-{}", self.kind.as_str(), slug_for_id(title));
            let mut id = base.clone();
            let mut n = 1;
            while db::work_id_exists(&tx, &id)? {
                n += 1;
                id = format!("{base}-{n}");
            }
            tx.execute(
                "INSERT INTO works(work_id,kind,title,title_norm,year,status,source,origin,created_at,updated_at,curated_at)
                 VALUES (?1,?2,?3,?4,?5,'curated','local','local',?6,?6,?6)",
                params![id, self.kind.as_str(), title, normalize(title), year, ts],
            )?;
            insert_alias(&tx, &id, &id, "work_id")?;
            (id, "create-work")
        };
        insert_alias(&tx, &id, title, "title")?;
        if authors_changed {
            tx.execute("DELETE FROM authors WHERE work_id=?1", [&id])?;
            for (i, name) in authors
                .split([';', '；', '、'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .enumerate()
            {
                tx.execute(
                    "INSERT INTO authors(work_id,position,name,name_norm) VALUES (?1,?2,?3,?4)",
                    params![id, i as i64, name, normalize(name)],
                )?;
            }
        }
        db::record_event(&tx, action, Some(&id), &json!({"kind": self.kind.as_str()}))?;
        db::rebuild_fts(&tx)?;
        tx.commit()?;
        Ok(id)
    }
}

pub(super) fn archive(cfg: &Config, old: &Work) -> Result<()> {
    ensure!(
        matches!(old.status.as_str(), "curated" | "remote-cache"),
        "不能删除此文献"
    );
    let mut conn = db::open_optional_rw_migrated(&cfg.db_path())?.context(STALE)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    check_current(&tx, old)?;
    tx.execute(
        "UPDATE works SET status='archived',updated_at=?2 WHERE work_id=?1",
        params![old.work_id, db::now()],
    )?;
    db::record_event(
        &tx,
        "archive-work",
        Some(&old.work_id),
        &json!({"previous_status": old.status}),
    )?;
    db::rebuild_fts(&tx)?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        groups,
        ingest::{ingest, IngestOptions},
        query::{find_in, FindOptions},
        semantic,
    };
    use std::fs;

    fn config(dir: &tempfile::TempDir) -> Config {
        Config {
            data_dir: dir.path().join("data"),
            corpus_root: dir.path().join("library"),
            model_dir: None,
        }
    }

    fn scan(cfg: &Config) -> Result<crate::ingest::IngestReport> {
        ingest(
            cfg,
            &IngestOptions {
                root: cfg.corpus_root.clone(),
                dry_run: false,
                convert: false,
                write_md: false,
            },
        )
    }

    #[test]
    fn empty_works_reserve_ids_and_keep_their_kind() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cfg = config(&dir);
        let mut form = Form::new(None)?;
        form.fields[0] = "  ".into();
        assert!(form.save(&cfg).is_err());
        assert!(!cfg.db_path().exists());
        form.fields[0] = "Example".into();
        let first = form.save(&cfg)?;
        let second = form.save(&cfg)?;
        assert_ne!(first, second);
        form.kind = Kind::Paper;
        let paper = form.save(&cfg)?;
        let conn = db::open_optional_readonly(&cfg.db_path())?.unwrap();
        let note = db::load_work(&conn, &first)?.unwrap();
        assert!(note.files.is_empty() && note.authors.is_empty() && note.year.is_none());
        assert_eq!(note.label(), "[LOCAL·note]");
        assert_eq!(note.origin, "local");
        assert_eq!(note.source, "local");
        let hits = find_in(
            &conn,
            "Example",
            &FindOptions {
                all: false,
                limit: 10,
            },
        )?;
        assert_eq!(hits.len(), 3);
        assert_eq!(
            hits.iter().find(|h| h.work_id == paper).unwrap().label(),
            "[LOCAL·curated]"
        );
        archive(&cfg, &note)?;
        fs::create_dir(&cfg.corpus_root)?;
        fs::write(cfg.corpus_root.join("example.md"), "# Different work\n")?;
        let report = scan(&cfg)?;
        assert_eq!(report.new_works, 1);
        assert_ne!(report.work_summaries[0].work_id, first);
        assert_ne!(report.work_summaries[0].work_id, second);
        assert_eq!(db::load_work(&conn, &first)?.unwrap().status, "archived");
        assert!(db::load_work(&conn, &second)?.unwrap().files.is_empty());
        Ok(())
    }

    #[test]
    fn imported_edits_survive_scan_and_archive_preserves_relations() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cfg = config(&dir);
        fs::create_dir(&cfg.corpus_root)?;
        let path = cfg.corpus_root.join("original.md");
        fs::write(
            &path,
            "---\ntitle: Original\nauthor: Old Author\nyear: 2000\n---\nBody",
        )?;
        let id = scan(&cfg)?.work_summaries[0].work_id.clone();
        let conn = db::open_or_create(&cfg.db_path())?;
        let old = db::load_work(&conn, &id)?.unwrap();
        let mut form = Form::new(Some(old))?;
        form.fields = ["Edited".into(), "张三；Doe, Jane".into(), "".into()];
        assert_eq!(form.save(&cfg)?, id);
        assert!(form.save(&cfg).is_err(), "reject a stale editor");
        scan(&cfg)?;
        let edited = db::load_work(&conn, &id)?.unwrap();
        assert_eq!(edited.title, "Edited");
        assert_eq!(edited.authors, ["张三", "Doe, Jane"]);
        assert_eq!(edited.year, None);
        let opts = FindOptions {
            all: true,
            limit: 10,
        };
        for q in ["Original", "Edited", "Jane"] {
            assert_eq!(find_in(&conn, q, &opts)?[0].work_id, id);
        }
        groups::add(&cfg, "Test", "Group")?;
        groups::add_work(&cfg, "Test", &id)?;
        conn.execute("INSERT INTO tags VALUES (?1,'paperlit:favorite')", [&id])?;
        conn.execute("INSERT INTO meta VALUES ('remark:' || ?1,'keep')", [&id])?;
        conn.execute(
            "INSERT INTO chunks(chunk_id,file_id,work_id,ordinal,char_start,char_end,text)
                      VALUES ('one',?1,?2,0,0,4,'Body')",
            params![edited.files[0].file_id, id],
        )?;
        assert_eq!(semantic::coverage(&conn)?, 1.0);
        archive(&cfg, &edited)?;
        assert_eq!(scan(&cfg)?.works, 0);
        assert!(find_in(&conn, "Edited", &opts)?.is_empty());
        assert!(groups::show(&cfg, "Test")?.works.is_empty());
        assert_eq!(groups::list_in(&conn)?[0].work_count, 0);
        let archived = db::load_work(&conn, &id)?.unwrap();
        assert_eq!(archived.groups, ["Test"]);
        assert_eq!(archived.status, "archived");
        assert_eq!(archived.files, edited.files);
        assert!(path.is_file());
        assert_eq!(
            conn.query_row(
                "SELECT value FROM meta WHERE key='remark:' || ?1",
                [&id],
                |r| r.get::<_, String>(0)
            )?,
            "keep"
        );
        assert_eq!(
            conn.query_row("SELECT count(*) FROM tags WHERE work_id=?1", [&id], |r| r
                .get::<_, i64>(
                0
            ))?,
            1
        );
        let mut extra = Form::new(None)?;
        extra.fields[0] = "Unindexed".into();
        extra.save(&cfg)?;
        assert_eq!(semantic::coverage(&conn)?, 0.0);
        assert_eq!(semantic::summary(&conn)?.works_indexed, 0);
        Ok(())
    }

    #[test]
    fn cache_cannot_be_edited_or_archived_after_concurrent_promotion() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cfg = config(&dir);
        let conn = db::open_or_create(&cfg.db_path())?;
        conn.execute_batch(
            "INSERT INTO works(work_id,kind,title,status,origin,created_at,updated_at)
                            VALUES('c','paper','Cached','remote-cache','remote:fixture:1',1,1)",
        )?;
        let old = db::load_work(&conn, "c")?.unwrap();
        assert!(Form::new(Some(old.clone())).is_err());
        conn.execute("UPDATE works SET status='curated' WHERE work_id='c'", [])?;
        assert!(archive(&cfg, &old).is_err());
        assert_eq!(db::load_work(&conn, "c")?.unwrap().status, "curated");
        Ok(())
    }
}
