use crate::{
    db::{read_setting, write_setting, Database, OWNER_ID},
    files::{file_exists, not_found},
    library::NOW,
    source_jobs, source_store, Error, Result,
};
use axum::{
    extract::{Path, Query, State},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route("/credentials", get(credentials).put(save_credential))
        .route("/sources", get(sources))
        .route("/sources/settings", axum::routing::put(save_settings))
        .route("/sources/cancel", post(cancel))
        .route("/sources/search-again", post(search_again))
        .route("/files/{id}/providers", get(providers))
        .route("/files/{id}/providers/{provider}", post(search))
        .route("/files/{id}/tags/refresh", post(refresh))
        .route("/files/{id}/matches/remove", post(remove_match))
}

fn credential(c: &rusqlite::Connection) -> Result<Value> {
    let saved:Option<(Option<String>,Option<String>,String)>=c.query_row("SELECT username,api_key,updated_at FROM provider_credentials WHERE user_id=?1 AND provider='SAUCENAO'",[OWNER_ID],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    Ok(match saved {
        Some((username, key, time)) => {
            json!({"provider":"SAUCENAO","username":username,"hasApiKey":key.is_some_and(|s|!s.is_empty()),"source":"db","updatedAt":time})
        }
        None => {
            json!({"provider":"SAUCENAO","username":null,"hasApiKey":false,"source":"none","updatedAt":null})
        }
    })
}

async fn credentials(State(db): State<Database>) -> Result<Json<Value>> {
    db.call(|c| Ok(Json(json!({"credentials":[credential(c)?]}))))
        .await
}

async fn save_credential(
    State(db): State<Database>,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let object = body
        .as_object()
        .ok_or_else(|| Error::Invalid("Send SauceNAO credentials as an object.".into()))?;
    if body["provider"] != "SAUCENAO"
        || object
            .keys()
            .any(|k| !["provider", "username", "apiKey"].contains(&k.as_str()))
    {
        return Err(Error::Invalid(
            "Use Accounts to change booru accounts. This form accepts SauceNAO only.".into(),
        ));
    }
    for name in ["username", "apiKey"] {
        if body.get(name).is_some_and(|v| {
            v.as_str()
                .is_none_or(|s| s.len() > 4096 || s.chars().any(char::is_control))
        }) {
            return Err(Error::Invalid(
                "Enter valid SauceNAO account details.".into(),
            ));
        }
    }
    db.call(move|c| {
        let tx=c.transaction()?;
        let previous:Option<(Option<String>,Option<String>)>=tx.query_row("SELECT username,api_key FROM provider_credentials WHERE user_id=?1 AND provider='SAUCENAO'",[OWNER_ID],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let (username,key)=previous.unwrap_or_default();
        let username=body["username"].as_str().map(str::to_owned).or(username);
        let key=body["apiKey"].as_str().map(str::to_owned).or(key);
        tx.execute(&format!("INSERT INTO provider_credentials (user_id,provider,username,api_key,updated_at) VALUES (?1,'SAUCENAO',?2,?3,{NOW}) ON CONFLICT(user_id,provider) DO UPDATE SET username=excluded.username,api_key=excluded.api_key,updated_at=excluded.updated_at"),params![OWNER_ID,username,key])?;
        tx.commit()?;
        Ok(Json(json!({"credential":credential(c)?})))
    }).await
}

fn settings(c: &rusqlite::Connection) -> Result<Value> {
    Ok(
        json!({"display":read_setting(c,"source_display",&json!([]))?,"targets":read_setting(c,"source_targets",&json!([]))?,"displayInitialized":read_setting(c,"source_display_initialized",&json!(false))?}),
    )
}

fn overview(c: &rusqlite::Connection, ready: &str) -> Result<Value> {
    let config = settings(c)?;
    let mut s=c.prepare("SELECT lower(coalesce(site.preset_key,site.id)),site.name,coalesce(found.hits,0)
        FROM user_booru_sites site LEFT JOIN (
            SELECT pairs.source,count(*) AS hits
            FROM (SELECT DISTINCT source,file_id FROM file_tags WHERE source_url IS NOT NULL) pairs
            JOIN files f ON f.id=pairs.file_id JOIN library_folders folders ON folders.id=f.folder_id
            WHERE folders.user_id=?1 GROUP BY pairs.source
        ) found ON found.source=coalesce(site.preset_key,site.id)
        WHERE site.user_id=?1 AND site.enabled=1 ORDER BY coalesce(found.hits,0) DESC,site.name COLLATE NOCASE,site.id LIMIT 64")?;
    let mut sources = s
        .query_map([OWNER_ID], |r| {
            let key = r.get::<_, String>(0)?;
            Ok(json!({"key":key,"label":r.get::<_,String>(1)?,"count":r.get::<_,i64>(2)?}))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let wd14_count: i64 = c.query_row("SELECT count(*) FROM (SELECT DISTINCT file_id FROM file_tags WHERE source='WD14') tagged JOIN files f ON f.id=tagged.file_id JOIN library_folders folders ON folders.id=f.folder_id WHERE folders.user_id=?1",[OWNER_ID],|r|r.get(0))?;
    if wd14_count > 0 || crate::wd14_store::enabled(c)? {
        sources.push(json!({"key":"wd14","label":"WD14","count":wd14_count}));
    }
    Ok(json!({"sources":sources,"settings":config,"progress":source_jobs::progress(c, ready)?}))
}

async fn sources(State(db): State<Database>) -> Result<Json<Value>> {
    let ready = source_jobs::ready(&db).await;
    db.read(move |c| Ok(Json(overview(c, &ready)?))).await
}

async fn save_settings(State(db): State<Database>, Json(body): Json<Value>) -> Result<Json<Value>> {
    let object = body
        .as_object()
        .ok_or_else(|| Error::Invalid("Send source settings as an object.".into()))?;
    for (name, value) in object {
        let valid = match name.as_str() {
            "display" | "targets" => value.as_array().is_some_and(|v| {
                v.len() <= 64
                    && v.iter().all(|v| {
                        v.as_str().is_some_and(|s| {
                            !s.is_empty()
                                && s.len() <= 200
                                && !s.chars().any(char::is_control)
                                && (name != "targets"
                                    || !(s.trim().eq_ignore_ascii_case("wd14")
                                        || s.trim().eq_ignore_ascii_case("manual")))
                        })
                    })
            }),
            "displayInitialized" => value.is_boolean(),
            _ => false,
        };
        if !valid {
            return Err(Error::Invalid("Choose valid file source settings.".into()));
        }
    }
    db.call(move |c| {
        let tx = c.transaction()?;
        for (name, key) in [
            ("display", "source_display"),
            ("targets", "source_targets"),
            ("displayInitialized", "source_display_initialized"),
        ] {
            if let Some(value) = body.get(name) {
                write_setting(&tx, key, value)?;
            }
        }
        tx.commit()?;
        Ok(())
    })
    .await?;
    // The counts take a moment on a large library: the screen reads them again on its own.
    Ok(Json(json!({"settings":db.read(settings).await?})))
}

/// Queues every file without a source now, after the files added since their last search.
async fn search_again(State(db): State<Database>) -> Result<Json<Value>> {
    db.call(|c| {
        let now: String = c.query_row(&format!("SELECT {NOW}"), [], |r| r.get(0))?;
        write_setting(c, source_jobs::SEARCH_AGAIN, &json!(now))
    })
    .await?;
    let ready = source_jobs::ready(&db).await;
    Ok(Json(
        json!({"progress":db.read(move |c| source_jobs::progress(c, &ready)).await?}),
    ))
}

/// `?ahead=true` adds the place of a queued file, which costs a read of the whole queue.
async fn providers(
    State(db): State<Database>,
    Path(id): Path<String>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Result<Response> {
    let ahead = query.get("ahead").is_some_and(|value| value == "true");
    let ready = source_jobs::ready(&db).await;
    db.call(move |c| {
        if !file_exists(c, &id)? {
            return Ok(not_found("File"));
        }
        // The saved matches still show when the settings behind the next search cannot be read.
        let next = source_jobs::next_search(c, &id, &ready, ahead).unwrap_or_else(|error| {
            eprintln!("Cannot read the next automatic search of a file: {error}");
            Value::Null
        });
        Ok(Json(json!({"providers":source_store::runs(c,&id)?,"nextSearch":next})).into_response())
    })
    .await
}

async fn search(
    State(db): State<Database>,
    Path((id, provider)): Path<(String, String)>,
) -> Result<Response> {
    Ok(
        match source_jobs::run(&db, &id, &provider.to_ascii_uppercase()).await? {
            Some(run) => Json(json!({"providerRun":run})).into_response(),
            None => not_found("File"),
        },
    )
}

async fn refresh(State(db): State<Database>, Path(id): Path<String>) -> Result<Response> {
    if let Some(updated) = source_jobs::refresh_file(&db, &id).await? {
        return Ok(Json(json!({"job":{"id":uuid::Uuid::new_v4().to_string(),"fileId":id,"status":"done","error":null},"updated":updated})).into_response());
    }
    Ok(not_found("File"))
}

async fn remove_match(
    State(db): State<Database>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Response> {
    let url = body["sourceUrl"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 8192)
        .ok_or_else(|| Error::Invalid("Choose a source match to remove.".into()))?
        .to_owned();
    let _guard = db.sources.writes.lock().await;
    let lookup = id.clone();
    let removed = db
        .call(move |c| source_store::remove_match(c, &lookup, &url))
        .await?;
    if !removed {
        return Ok(not_found("File"));
    }
    source_jobs::refresh_saved(&db, &id).await?;
    db.call(move|c| {
        let tags = crate::tags::view(c,&id)?;
        Ok(Json(json!({"status":"ok","providers":source_store::runs(c,&id)?,"tags":tags["tags"],"implied":tags["implied"]})).into_response())
    }).await
}

async fn cancel(State(db): State<Database>) -> Json<Value> {
    let running = db.sources.writes.try_lock().is_err();
    if running {
        db.sources
            .cancel
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }
    Json(json!({"cancelled":running}))
}

#[cfg(test)]
mod tests;
