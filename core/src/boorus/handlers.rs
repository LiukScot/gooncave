//! The booru site routes: create, update, remove, reorder, sign in, test and detect.

use super::*;

pub(super) async fn create(
    State(db): State<Database>,
    p: std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<Response> {
    let v = payload(p)?;
    validate(&v, true)?;
    let id = uuid::Uuid::new_v4().to_string();
    let return_id = id.clone();
    let duplicate=db.call(move|c|{
 let tx=c.transaction()?;let base=text(&v,"baseUrl",2000,true)?.unwrap().trim_end_matches('/').to_owned();
 let count:i64=tx.query_row("SELECT count(*) FROM user_booru_sites WHERE user_id=?1",[OWNER_ID],|r|r.get(0))?;
 if count>=MAX_SITES as i64{return Err(Error::Invalid(format!("Use at most {MAX_SITES} booru sites.")));}
 let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM user_booru_sites WHERE user_id=?1 AND base_url=?2)",params![OWNER_ID,base],|r|r.get(0))?;
 if exists{return Ok(true);}
 let order:i64=tx.query_row("SELECT COALESCE(MAX(sort_order)+1,0) FROM user_booru_sites WHERE user_id=?1",[OWNER_ID],|r|r.get(0))?;
 let engine=text(&v,"engine",30,true)?;
 // A known site keeps its preset key when added by hand: favorites, read marks and sync records
 // name it by that key, and under its own id they would look missing and download again.
 let preset=presets().as_array().into_iter().flatten().find(|p|p["baseUrl"]==base.as_str()&&p["engine"].as_str()==engine.as_deref()).and_then(|p|p["key"].as_str()).map(str::to_owned);
 tx.execute(&format!("INSERT INTO user_booru_sites (id,user_id,name,engine,base_url,username,api_key,session_cookie,is_preset,preset_key,enabled,sort_order,site_auto_sync_midnight,site_reverse_sync_enabled,site_auto_fav_enabled,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?14,?15,?9,?10,?11,?12,?13,{NOW},{NOW})"),params![id,OWNER_ID,text(&v,"name",100,true)?,engine,base,text(&v,"username",100,false)?,text(&v,"apiKey",4096,false)?,text(&v,"sessionCookie",8192,false)?,v["enabled"].as_bool().unwrap_or(true),order,v["siteAutoSyncMidnight"].as_bool().unwrap_or(false),v["siteReverseSyncEnabled"].as_bool().unwrap_or(false),v["siteAutoFavEnabled"].as_bool().unwrap_or(false),preset.is_some(),preset])?;
 tx.commit()?;Ok(false)}).await?;
    if duplicate {
        return Ok((
            StatusCode::CONFLICT,
            Json(json!({"error":"A site with this address already exists."})),
        )
            .into_response());
    }
    Ok(Json(json!({"site":site(&db,return_id).await?.unwrap().public})).into_response())
}
pub(super) async fn update(
    State(db): State<Database>,
    Path(id): Path<String>,
    p: std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<Response> {
    let v = payload(p)?;
    validate(&v, false)?;
    let Some(existing) = site(&db, id.clone()).await? else {
        return Ok(crate::files::not_found("Site"));
    };
    let return_id = id.clone();
    let duplicate=db.call(move|c|{
 let tx=c.transaction()?;
 if !existing.public["isPreset"].as_bool().unwrap_or(false){
 if let Some(base)=text(&v,"baseUrl",2000,false)?{
 let base=base.trim_end_matches('/');let conflict:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM user_booru_sites WHERE user_id=?1 AND id<>?2 AND base_url=?3)",params![OWNER_ID,id,base],|r|r.get(0))?;
 if conflict{return Ok(true);}tx.execute("UPDATE user_booru_sites SET base_url=?1 WHERE id=?2 AND user_id=?3",params![base,id,OWNER_ID])?;
 // Saved secrets stay with the server they were made for; new ones in this request are applied below.
 if !crate::booru_http::same_origin(&existing.base,base){tx.execute("UPDATE user_booru_sites SET api_key=NULL,session_cookie=NULL WHERE id=?1 AND user_id=?2",params![id,OWNER_ID])?;}
 }
 if let Some(engine)=text(&v,"engine",30,false)?{tx.execute("UPDATE user_booru_sites SET engine=?1 WHERE id=?2 AND user_id=?3",params![engine,id,OWNER_ID])?;}}
 for (key,column,max) in [("name","name",100),("username","username",100),("apiKey","api_key",4096),("sessionCookie","session_cookie",8192)]{
 if v.get(key).is_some(){let value=text(&v,key,max,key=="name")?;tx.execute(&format!("UPDATE user_booru_sites SET {column}=?1 WHERE id=?2 AND user_id=?3"),params![value,id,OWNER_ID])?;}}
 for (key,column) in [("enabled","enabled"),("siteAutoSyncMidnight","site_auto_sync_midnight"),("siteReverseSyncEnabled","site_reverse_sync_enabled"),("siteAutoFavEnabled","site_auto_fav_enabled")]{
 if let Some(value)=v[key].as_bool(){tx.execute(&format!("UPDATE user_booru_sites SET {column}=?1 WHERE id=?2 AND user_id=?3"),params![value,id,OWNER_ID])?;}}
 tx.execute(&format!("UPDATE user_booru_sites SET updated_at={NOW} WHERE id=?1 AND user_id=?2"),params![id,OWNER_ID])?;
 tx.commit()?;Ok(false)}).await?;
    if duplicate {
        return Ok((
            StatusCode::CONFLICT,
            Json(json!({"error":"A site with this address already exists."})),
        )
            .into_response());
    }
    Ok(Json(json!({"site":site(&db,return_id).await?.unwrap().public})).into_response())
}
pub(super) async fn removal(
    State(db): State<Database>,
    Path(id): Path<String>,
) -> Result<Response> {
    let counts = db
        .call(move |c| crate::site_removal::counts(c, &id))
        .await?;
    let Some(counts) = counts else {
        return Ok(crate::files::not_found("Site"));
    };
    Ok(
        Json(json!({"onlineOnly":counts.online_only,"downloaded":counts.downloaded}))
            .into_response(),
    )
}
pub(super) async fn remove(
    State(db): State<Database>,
    Path(id): Path<String>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Result<Response> {
    let delete_downloaded = match query.get("downloaded").map(String::as_str) {
        None | Some("keep") => false,
        Some("delete") => true,
        Some(_) => return Err(Error::Invalid("downloaded must be keep or delete.".into())),
    };
    let removed = db
        .call(move |c| {
            let tx = c.transaction()?;
            let removed = crate::site_removal::remove_site(&tx, &id, delete_downloaded)?;
            tx.commit()?;
            Ok(removed)
        })
        .await?;
    let Some(removed) = removed else {
        return Ok(crate::files::not_found("Site"));
    };
    crate::site_removal::clean_up(&db, removed).await?;
    Ok(Json(json!({"ok":true})).into_response())
}
pub(super) async fn reorder(
    State(db): State<Database>,
    p: std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>> {
    let v = payload(p)?;
    let ids = v["orderedIds"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= MAX_SITES)
        .ok_or_else(|| Error::Invalid("Supply the site's orderedIds list.".into()))?
        .clone();
    db.call(move |c| {
        let tx = c.transaction()?;
        let mut seen = std::collections::HashSet::new();
        for (i, id) in ids.iter().enumerate() {
            let id = id
                .as_str()
                .filter(|s| seen.insert(*s))
                .ok_or_else(|| Error::Invalid("Site IDs must be unique strings.".into()))?;
            if tx.execute(
                "UPDATE user_booru_sites SET sort_order=?1 WHERE id=?2 AND user_id=?3",
                params![i as i64, id, OWNER_ID],
            )? != 1
            {
                return Err(Error::Invalid(
                    "The ordered list contains an unknown site.".into(),
                ));
            }
        }
        tx.commit()?;
        Ok(())
    })
    .await?;
    list(State(db)).await
}
/// Opens the browser engine's sign-in window and returns the session it ended with.
/// The frontend saves it through the normal credential update.
pub(super) async fn sign_in(
    State(db): State<Database>,
    Path(id): Path<String>,
) -> Result<Response> {
    let Some(site) = site(&db, id).await? else {
        return Ok(crate::files::not_found("Site"));
    };
    if browser_site(&site.engine, &site.base).is_none() {
        return Err(Error::Invalid(
            "Signing in from GoonCave works only for FurAffinity and Rule34.".into(),
        ));
    }
    let browser = crate::browser::get().ok_or(Error::Unavailable(
        "Signing in from GoonCave needs the GoonCave app. Paste the cookies instead.",
    ))?;
    Ok(
        match browser
            .sign_in(booru_engines::website(&site))
            .await
            .map_err(Error::Remote)?
        {
            Some((cookie, username)) => {
                Json(json!({"sessionCookie": cookie, "username": username})).into_response()
            }
            None => Json(json!({"sessionCookie": null, "username": null})).into_response(),
        },
    )
}
pub(super) async fn test(State(db): State<Database>, Path(id): Path<String>) -> Result<Response> {
    let Some(site) = site(&db, id).await? else {
        return Ok(crate::files::not_found("Site"));
    };
    let transport = booru_http::Transport::default();
    let result = booru_engines::search(&transport, &site, &booru_engines::Search::default()).await;
    let mut response = match &result {
        Ok(_) => json!({"ok":true}),
        Err(e) => json!({"ok":false,"error":e.to_string()}),
    };
    if site.cookie.is_some() && matches!(site.engine.as_str(), "gelbooru" | "furaffinity") {
        response["cookie"] = match result {
            Ok(posts) => match booru_engines::check_cookie(&transport, &site, &posts).await {
                Ok(()) => json!({"ok":true}),
                Err(e) => json!({"ok":false,"error":e.to_string()}),
            },
            Err(e) => json!({"ok":false,"error":e.to_string()}),
        };
    }
    Ok(Json(response).into_response())
}
pub(super) async fn detect(
    p: std::result::Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<Response> {
    let v = payload(p)?;
    let base = text(&v, "baseUrl", 2000, true)?.unwrap();
    booru_http::url(&base)?;
    if let Some(preset) = presets()
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["baseUrl"].as_str() == Some(base.trim_end_matches('/')))
    {
        let engine = preset["engine"].as_str().unwrap();
        return Ok(Json(json!({"engine":engine,"confidence":"hostname","credentialSchema":schema(engine),"defaultCapabilities":capabilities(engine),"supportsSessionCookie":matches!(engine,"gelbooru"|"furaffinity"),"sample":null,"attempts":[]})).into_response());
    }
    // Detection probes public reads only; credentials are added after the engine is known.
    let transport = booru_http::Transport::default();
    let mut attempts = Vec::new();
    let deadline = tokio::time::Instant::now() + DETECTION_TIMEOUT;
    for engine in ENGINES {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        let site = Site {
            id: String::new(),
            name: "Site".into(),
            engine: (*engine).into(),
            base: base.clone(),
            username: None,
            key: None,
            cookie: None,
            enabled: true,
            public: Value::Null,
        };
        match tokio::time::timeout(remaining.min(PROBE_TIMEOUT), booru_engines::probe(&transport, &site)).await {
            Ok(Ok(true)) => return Ok(Json(json!({"engine":engine,"confidence":"probe","credentialSchema":schema(engine),"defaultCapabilities":capabilities(engine),"supportsSessionCookie":matches!(*engine,"gelbooru"|"furaffinity"),"sample":null,"attempts":attempts})).into_response()),
            Ok(Ok(false)) => attempts.push(json!({"engine":engine,"status":"no-match"})),
            Ok(Err(_)) | Err(_) => attempts.push(json!({"engine":engine,"status":"network-error"})),
        }
    }
    Ok((StatusCode::UNPROCESSABLE_ENTITY,Json(json!({"error":"unknown","message":"The site's engine could not be identified. Choose its engine manually.","attempts":attempts,"tried":ENGINES}))).into_response())
}
