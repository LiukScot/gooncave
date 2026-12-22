use super::*;

#[test]
fn only_model_hosts_can_receive_download_redirects() {
    for url in [
        "https://huggingface.co/model",
        "https://cas-bridge.xethub.hf.co/blob",
    ] {
        assert!(permitted_download(&url.parse().unwrap()));
    }
    #[cfg(target_os = "ios")]
    for url in [
        "https://github.com/LiukScot/gooncave/releases/download/wd14-coreml-3/weight.bin",
        "https://release-assets.githubusercontent.com/blob",
        "https://objects.githubusercontent.com/blob",
    ] {
        assert!(permitted_download(&url.parse().unwrap()));
    }
    for url in [
        "http://huggingface.co/model",
        "https://huggingface.co.evil.example/model",
        "https://127.0.0.1/model",
        "https://user@huggingface.co/model",
        "https://hf.co:444/model",
        "https://githubusercontent.com/model",
    ] {
        assert!(!permitted_download(&url.parse().unwrap()));
    }
}

#[tokio::test]
async fn cancelled_or_disabled_jobs_cannot_overwrite_tags() {
    use crate::{db::OWNER_ID, library::NOW};
    let temporary = tempfile::tempdir().unwrap();
    let db = Database::open(
        &temporary.path().join("data"),
        &temporary.path().join("library"),
    )
    .unwrap();
    let snapshot = db.call(|c| {
            c.execute(&format!("INSERT INTO folders (id,user_id,path,type,status,created_at,updated_at) VALUES ('folder',?1,'/fixture','LOCAL','IDLE',{NOW},{NOW})"),[OWNER_ID])?;
            c.execute("INSERT INTO active_library_folders (id) VALUES ('folder')",[])?;
            c.execute(&format!("INSERT INTO files (id,folder_id,location_type,path,size_bytes,mtime,sha256,media_type,created_at,updated_at) VALUES ('file','folder','LOCAL','/fixture/image.png',1,{NOW},'digest','IMAGE',{NOW},{NOW})"),[])?;
            c.execute(&format!("INSERT INTO file_tags (file_id,tag,canonical_tag,category,source,created_at,updated_at) VALUES ('file','manual_tag','manual_tag','general','MANUAL',{NOW},{NOW})"),[])?;
            c.execute(&format!("INSERT INTO file_tag_suppressions (file_id,tag,created_at) VALUES ('file','blue_eyes',{NOW})"),[])?;
            wd14_store::set_enabled(c,true)?;
            Ok(crate::source_store::file(c,"file")?.unwrap())
        }).await.unwrap();
    let tags = vec![wd14_model::Tag {
        name: "blue_eyes".into(),
        category: "general",
        score: 0.8,
    }];
    let old = *db.wd14.cancel.borrow();
    db.wd14.cancel.send_modify(|n| *n += 1);
    assert!(!finish(&db, old, &snapshot, tags.clone()).await.unwrap());
    let current = *db.wd14.cancel.borrow();
    assert!(finish(&db, current, &snapshot, tags.clone()).await.unwrap());
    db.call(|c| wd14_store::set_enabled(c, false))
        .await
        .unwrap();
    assert!(!finish(&db, current, &snapshot, Vec::new()).await.unwrap());
    db.call(|c| {
        assert_eq!(
            c.query_row(
                "SELECT count(*) FROM file_tags WHERE source='MANUAL'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            1
        );
        assert_eq!(
            c.query_row(
                "SELECT count(*) FROM file_tags WHERE source='WD14'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            1
        );
        assert_eq!(
            c.query_row("SELECT count(*) FROM file_tag_suppressions", [], |r| r
                .get::<_, i64>(0))?,
            1
        );
        assert_eq!(
            c.query_row("SELECT count(*) FROM wd14_results", [], |r| r
                .get::<_, i64>(0))?,
            1
        );
        Ok(())
    })
    .await
    .unwrap();
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[tokio::test]
#[ignore = "Downloads 389 MB of pinned model weights; CI runs this integration test separately"]
async fn matches_python_reference_images() {
    let temporary = tempfile::tempdir().unwrap();
    let db = Database::open(
        &temporary.path().join("data"),
        &temporary.path().join("library"),
    )
    .unwrap();
    // CI keeps the model between runs: Hugging Face refuses runners that ask too often.
    let directory = std::env::var_os("WD14_TEST_MODEL_DIR")
        .map_or_else(|| temporary.path().join("model"), Into::into);
    download(&db, &directory).await.unwrap();
    let mut model = Model::load(&directory).unwrap();
    let reference: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/wd14/python-tags.json")).unwrap();
    for (name, bytes) in [
        (
            "solid",
            include_bytes!("../../tests/fixtures/wd14/solid.png").as_slice(),
        ),
        (
            "gradient",
            include_bytes!("../../tests/fixtures/wd14/gradient.png").as_slice(),
        ),
        (
            "pattern",
            include_bytes!("../../tests/fixtures/wd14/pattern.png").as_slice(),
        ),
    ] {
        let tags = model.tag(bytes).unwrap();
        let expected = wd14_store::parse(&reference[name].to_string()).unwrap();
        assert_eq!(tags.len(), expected.len(), "{name}: different tag count");
        for tag in tags {
            let expected = expected
                .iter()
                .find(|t| t.name == tag.name)
                .unwrap_or_else(|| panic!("{name}: unexpected tag {}", tag.name));
            assert_eq!(
                tag.category, expected.category,
                "{name}: {} category",
                tag.name
            );
            assert!(
                (tag.score - expected.score).abs() <= 0.001,
                "{name}: {} score {} vs {}",
                tag.name,
                tag.score,
                expected.score
            );
        }
    }
}
