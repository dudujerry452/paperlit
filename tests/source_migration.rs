use paperlit::{db, schema};
use rusqlite::Connection;

#[test]
fn v2_read_then_migrate_without_losing_origin() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("catalog.db");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(schema::CREATE_SQL).unwrap();
    conn.execute_batch(schema::GROUPS_SQL).unwrap();
    conn.execute_batch(
        "PRAGMA user_version = 2;
         INSERT INTO works(work_id,kind,title,origin,created_at,updated_at)
         VALUES ('old','paper','Old','remote:openalex:10.1234/doc:part',1,2),
                ('note','note','Note','local',1,2);",
    )
    .unwrap();
    drop(conn);
    for version in [2, 3] {
        let conn = if version == 2 {
            db::open_optional_readonly(&db_path).unwrap().unwrap()
        } else {
            db::open_or_create(&db_path).unwrap()
        };
        let work = db::load_work(&conn, "old").unwrap().unwrap();
        assert_eq!(db::schema_version(&conn).unwrap(), version);
        assert_eq!(work.origin, "remote:openalex:10.1234/doc:part");
        assert_eq!(work.source, "openalex");
        assert_eq!(work.source_id.as_deref(), Some("10.1234/doc:part"));
        assert_eq!(
            db::load_work(&conn, "note").unwrap().unwrap().source,
            "local"
        );
    }
    db::open_or_create(&db_path).unwrap();
}
