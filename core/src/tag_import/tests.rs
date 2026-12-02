use super::*;
use std::io::Write;
fn export(dir: &Path, name: &str, text: &str) {
    let file = std::fs::File::create(dir.join(format!("{name}.csv.gz"))).unwrap();
    let mut gzip = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    gzip.write_all(text.as_bytes()).unwrap();
    gzip.finish().unwrap();
}
#[test]
fn imports_quoted_csv_conflicting_aliases_categories_and_cyclic_implications() {
    let dir = tempfile::tempdir().unwrap();
    export(dir.path(),"tag_aliases","status,antecedent_name,consequent_name,reason\nactive,puppy,dog,\"two,\nlines\"\nactive,2d,invalid_tag,x\nactive,female/?,ambiguous,x\npending,old,new,x\n");
    export(dir.path(),"tag_implications","status,antecedent_name,consequent_name\nactive,dog,animal\nactive,animal,living\nactive,living,animal\n");
    export(
        dir.path(),
        "tags",
        "name,category,post_count\ndog,5,2\nplain,0,3\ndead,1,0\ninvalid,6,3\n",
    );
    stage(
        dir.path(),
        vec![
            ("dog".into(), "puppy".into()),
            ("hound".into(), "dog".into()),
        ],
        vec![("puppy".into(), "dog".into())],
    )
    .unwrap();
    let c = Connection::open(dir.path().join("vocabulary.sqlite")).unwrap();
    assert_eq!(tags::canonical(&c, "hound").unwrap(), "dog");
    assert_eq!(tags::canonical(&c, "2d").unwrap(), "2d");
    let count: i64 = c
        .query_row(
            "SELECT count(*) FROM tag_implications WHERE tag='dog'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 2);
    let category: String = c
        .query_row(
            "SELECT category FROM tag_categories WHERE tag='dog'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(category, "species");
    let count: i64 = c
        .query_row("SELECT count(*) FROM tag_categories", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 2);
}
#[test]
fn malformed_csv_is_rejected_before_replacing_the_vocabulary() {
    assert!(csv_rows(
        "name,category\ndog,1\n".as_bytes(),
        &["name", "category", "post_count"],
        |_, _| Ok(())
    )
    .is_err());
    assert!(pair(&json!({"id":1,"antecedent_name":"a"})).is_err());
}
#[tokio::test]
async fn vocabulary_replacement_is_atomic_and_preserves_custom_aliases_and_manual_categories() {
    let directory = tempfile::tempdir().unwrap();
    let db = Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    let stage_dir = tempfile::tempdir().unwrap();
    export(
        stage_dir.path(),
        "tag_aliases",
        "status,antecedent_name,consequent_name\nactive,puppy,dog\n",
    );
    export(
        stage_dir.path(),
        "tag_implications",
        "status,antecedent_name,consequent_name\nactive,dog,animal\n",
    );
    export(
        stage_dir.path(),
        "tags",
        "name,category,post_count\npuppy,5,1\n",
    );
    stage(stage_dir.path(), vec![], vec![]).unwrap();
    let path = stage_dir.path().join("vocabulary.sqlite");
    let staged = path.clone();
    db.call(move |c| {
            c.execute_batch("INSERT INTO folders (id,user_id,path,type,created_at,updated_at,status) VALUES ('f','device-owner','/example','LOCAL','now','now','IDLE');
                INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES ('f','f','LOCAL','a',1,'now','a','IMAGE','now','now');
                INSERT INTO file_tags (file_id,tag,canonical_tag,category,source,created_at,updated_at) VALUES ('f','puppy','puppy','artist','MANUAL','now','now'),('f','puppy','puppy','general','E621','now','now');
                INSERT INTO tag_aliases VALUES ('puppy','custom_dog','custom'),('old','old_tag','e621');
                CREATE TRIGGER fail_import BEFORE INSERT ON tag_db_meta WHEN NEW.key='imported_at' BEGIN SELECT RAISE(ABORT,'disk failure'); END;")?;
            assert!(apply(c,&staged).is_err());
            assert_eq!(tags::canonical(c,"old")?,"old_tag");
            assert_eq!(meta(c,"imported_at")?,None);
            c.execute_batch("DROP TRIGGER fail_import")?;
            apply(c,&staged)?;
            assert_eq!(tags::canonical(c,"puppy")?,"custom_dog");
            assert_eq!(tags::canonical(c,"old")?,"old");
            assert_eq!(meta(c,"state")?.as_deref(),Some("ready"));
            c.execute("INSERT INTO active_library_folders (id) VALUES ('f')",[])?;
            assert!(!needs_refresh(c)?);
            c.execute("UPDATE tag_db_meta SET value='2000-01-01T00:00:00Z' WHERE key='imported_at'",[])?;
            assert!(needs_refresh(c)?);
            c.execute(&format!("INSERT INTO tag_db_meta VALUES ('attempted_at',{NOW})"),[])?;
            assert!(!needs_refresh(c)?);
            set_meta(c,"state","queued")?;
            assert!(needs_refresh(c)?);
            for (source,expected) in [("MANUAL","artist"),("E621","species")] {
                let (canonical,category):(String,String)=c.query_row("SELECT canonical_tag,category FROM file_tags WHERE source=?1",[source],|r|Ok((r.get(0)?,r.get(1)?)))?;
                assert_eq!(canonical,"custom_dog");assert_eq!(category,expected);
            }
            Ok(())
        }).await.unwrap();
}
