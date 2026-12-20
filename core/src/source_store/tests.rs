use super::*;

fn site() -> Site {
    Site {
        id: "test".into(),
        name: "Test".into(),
        engine: "e621".into(),
        base: "https://e621.net".into(),
        username: None,
        key: None,
        cookie: None,
        enabled: true,
        public: json!({"presetKey":"E621"}),
    }
}

#[test]
fn source_candidates_require_matching_host_and_post_path() {
    assert_eq!(
        candidate(&site(), "https://e621.net/posts/12"),
        Some("12".into())
    );
    for address in [
        "https://e621.net.evil.example/posts/12",
        "https://e621.net/users/12",
        "https://e621.net/posts/12/extra",
        "https://e621.net:444/posts/12",
    ] {
        assert!(candidate(&site(), address).is_none(), "{address}");
    }
}

#[test]
fn source_candidates_read_each_engine_s_post_address() {
    let on = |engine: &str, base: &str| Site {
        engine: engine.into(),
        base: base.into(),
        ..site()
    };
    let gelbooru = on("gelbooru", "https://gelbooru.com");
    assert_eq!(
        candidate(
            &gelbooru,
            "https://www.gelbooru.com/index.php?page=post&s=view&id=5"
        ),
        Some("5".into())
    );
    for address in [
        "https://gelbooru.com/posts/5",
        "https://gelbooru.com/index.php?page=post&s=list&id=5",
        "https://gelbooru.com/index.php?page=post&s=view",
    ] {
        assert!(candidate(&gelbooru, address).is_none(), "{address}");
    }
    assert_eq!(
        candidate(
            &on("moebooru", "https://yande.re"),
            "https://yande.re/post/show/9/"
        ),
        Some("9".into())
    );
    assert!(candidate(
        &on("unknown", "https://e621.net"),
        "https://e621.net/posts/12"
    )
    .is_none());
    for address in [
        "ftp://e621.net/posts/12",
        "https://user:pw@e621.net/posts/12",
    ] {
        assert!(candidate(&site(), address).is_none(), "{address}");
    }
    let off = Site {
        enabled: false,
        ..site()
    };
    assert!(candidate(&off, "https://e621.net/posts/12").is_none());
}

#[tokio::test]
async fn refresh_preserves_manual_tags_suppressions_and_richer_categories() {
    let directory = tempfile::tempdir().unwrap();
    let db = crate::db::Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    db.call(|c| {
            c.execute(&format!("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE',{NOW},{NOW})"),[OWNER_ID])?;
            c.execute("INSERT INTO active_library_folders (id) VALUES ('folder')",[])?;
            c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES ('file','folder','LOCAL','/fixture/image.png',1,{NOW},'digest','IMAGE',{NOW},{NOW})"),[])?;
            c.execute(&format!("INSERT INTO file_tags (file_id,tag,canonical_tag,category,source,created_at,updated_at) VALUES ('file','manual_tag','manual_tag','general','MANUAL',{NOW},{NOW})"),[])?;
            c.execute(&format!("INSERT INTO file_tag_suppressions (file_id,tag,created_at) VALUES ('file','blue_eyes',{NOW})"),[])?;
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,preset_key,enabled,sort_order,created_at,updated_at) VALUES ('test',?1,'Test','e621','https://e621.net',1,'E621',1,0,{NOW},{NOW})"),[OWNER_ID])?;
            let snapshot=file(c,"file")?.unwrap();
            let post=json!({"tags":[{"tag":"test_artist","category":"artist"},{"tag":"blue_eyes","category":"general"}]});
            assert!(apply_tags(c,&snapshot,&site(),"https://e621.net/posts/12",&post)?);
            assert!(!apply_tags(c,&snapshot,&site(),"https://e621.net/posts/12",&json!({"tags":[{"tag":"blue_eyes","category":"general"}]}))?);
            let e6ai=json!({"tags":[{"tag":"sysns","category":"director"},{"tag":"pokemon","category":"franchise"}]});
            assert!(apply_tags(c,&snapshot,&site(),"https://e621.net/posts/12",&e6ai)?);
            assert_eq!(c.query_row("SELECT category FROM file_tags WHERE tag='sysns'",[],|r|r.get::<_,String>(0))?,"director");
            assert!(apply_tags(c,&snapshot,&site(),"https://e621.net/posts/12",&json!({"tags":[{"tag":"x","category":"Bad Category"}]})).is_err());
            assert!(apply_tags(c,&snapshot,&site(),"https://e621.net/posts/12",&post)?);
            let good = begin(c,"file","FLUFFLE")?;
            assert!(finish(c,&snapshot,&good,&[],None,false)?);
            for _ in 0..70 {
                let failed = begin(c,"file","FLUFFLE")?;
                assert!(finish(c,&snapshot,&failed,&[],Some("Provider unavailable"),false)?);
            }
            let history = runs(c,"file")?;
            assert!(history.len() <= 64);
            assert!(history.iter().any(|row| row["id"] == good && row["status"] == "COMPLETED"));
            assert_eq!(c.query_row("SELECT count(*) FROM file_tags WHERE source='MANUAL'",[],|r|r.get::<_,i64>(0))?,1);
            assert_eq!(c.query_row("SELECT category FROM file_tags WHERE tag='test_artist'",[],|r|r.get::<_,String>(0))?,"artist");
            assert_eq!(c.query_row("SELECT count(*) FROM file_tag_suppressions WHERE tag='blue_eyes'",[],|r|r.get::<_,i64>(0))?,1);
            c.execute("UPDATE user_booru_sites SET api_key='changed' WHERE id='test'",[])?;
            assert!(!apply_tags(c,&snapshot,&site(),"https://e621.net/posts/12",&post)?);
            c.execute("UPDATE user_booru_sites SET api_key=NULL WHERE id='test'",[])?;
            c.execute("UPDATE files SET sha256='changed' WHERE id='file'",[])?;
            assert!(!apply_tags(c,&snapshot,&site(),"https://e621.net/posts/12",&post)?);
            Ok(())
        }).await.unwrap();
}

#[tokio::test]
async fn a_failed_tag_write_leaves_the_file_unread_for_the_tag_refresh() {
    let directory = tempfile::tempdir().unwrap();
    let db = crate::db::Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    db.call(|c| {
            c.execute(&format!("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE',{NOW},{NOW})"),[OWNER_ID])?;
            c.execute("INSERT INTO active_library_folders (id) VALUES ('folder')",[])?;
            c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES ('file','folder','LOCAL','/fixture/image.png',1,{NOW},'digest','IMAGE',{NOW},{NOW})"),[])?;
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,preset_key,enabled,sort_order,created_at,updated_at) VALUES ('test',?1,'Test','e621','https://e621.net',1,'E621',1,0,{NOW},{NOW})"),[OWNER_ID])?;
            c.execute_batch("CREATE TEMP TRIGGER refuse_tags BEFORE INSERT ON file_tags BEGIN SELECT RAISE(ABORT, 'disk full'); END;")?;
            let snapshot=file(c,"file")?.unwrap();
            let post=json!({"tags":[{"tag":"test_artist","category":"artist"}]});
            assert!(apply_tags(c,&snapshot,&site(),"https://e621.net/posts/12",&post).is_err());
            assert_eq!(c.query_row("SELECT count(*) FROM site_tag_reads",[],|r|r.get::<_,i64>(0))?,0);
            Ok(())
        }).await.unwrap();
}

#[tokio::test]
async fn uncategorised_site_tags_take_the_vocabulary_category() {
    let directory = tempfile::tempdir().unwrap();
    let db = crate::db::Database::open(
        &directory.path().join("data"),
        &directory.path().join("library"),
    )
    .unwrap();
    db.call(|c| {
            c.execute(&format!("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE',{NOW},{NOW})"),[OWNER_ID])?;
            c.execute("INSERT INTO active_library_folders (id) VALUES ('folder')",[])?;
            c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES ('file','folder','LOCAL','/fixture/image.png',1,{NOW},'digest','IMAGE',{NOW},{NOW})"),[])?;
            c.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,is_preset,preset_key,enabled,sort_order,created_at,updated_at) VALUES ('test',?1,'Test','e621','https://e621.net',1,'E621',1,0,{NOW},{NOW})"),[OWNER_ID])?;
            c.execute("INSERT INTO tag_categories (tag,category) VALUES ('some_character','character'),('beach','general')",[])?;
            let snapshot=file(c,"file")?.unwrap();
            // A site without categories (rule34) sends every tag as general.
            let post=json!({"tags":[{"tag":"some_character","category":"general"},{"tag":"beach","category":"general"},{"tag":"unknown_tag","category":"general"}]});
            assert!(apply_tags(c,&snapshot,&site(),"https://e621.net/posts/12",&post)?);
            let category=|c:&Connection,tag:&str| c.query_row("SELECT category FROM file_tags WHERE tag=?1",[tag],|r|r.get::<_,String>(0));
            assert_eq!(category(c,"some_character")?,"character");
            assert_eq!(category(c,"beach")?,"general");
            assert_eq!(category(c,"unknown_tag")?,"general");
            // Both normalize to `:)`: one tag is kept, with the category that says more.
            let post=json!({"tags":[{"tag":">:)","category":"meta"},{"tag":":)","category":"general"}]});
            assert!(apply_tags(c,&snapshot,&site(),"https://e621.net/posts/12",&post)?);
            assert_eq!(category(c,":)")?,"meta");
            let post=json!({"tags":[{"tag":":)","category":"general"},{"tag":">:)","category":"meta"}]});
            assert!(apply_tags(c,&snapshot,&site(),"https://e621.net/posts/12",&post)?);
            assert_eq!(category(c,":)")?,"meta");
            Ok(())
        }).await.unwrap();
}

#[test]
fn source_tags_keep_usable_names_and_any_well_formed_category() {
    let tags = validated_tags(&[
        json!({"tag": "Big Ears", "category": "director"}),
        json!({"tag": "scan", "category": "metadata"}),
        json!({"tag": "fox"}),
        json!({"tag": "invalid_tag", "category": "general"}),
        json!({"tag": "   "}),
    ])
    .unwrap();
    let names = tags
        .iter()
        .map(|(name, category)| (name.as_str(), category.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            ("big_ears", "director"),
            ("scan", "meta"),
            ("fox", "general")
        ]
    );
    for invalid in [
        json!({"tag": 7}),
        json!({"tag": "x".repeat(501)}),
        json!({"tag": "fox", "category": "Species"}),
        json!({"tag": "fox", "category": ""}),
        json!({"tag": "fox", "category": "a".repeat(33)}),
    ] {
        assert!(
            validated_tags(std::slice::from_ref(&invalid)).is_err(),
            "{invalid}"
        );
    }
}
