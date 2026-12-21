use crate::{
    booru_engines, booru_http,
    db::{Database, OWNER_ID},
    library::NOW,
    Error, Result,
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rusqlite::{params, OptionalExtension, Row};
use serde_json::{json, Value};

pub(crate) mod access;
mod handlers;
mod site_keys;
mod validation;
use handlers::*;
pub(crate) use {site_keys::*, validation::*};

pub(crate) const ENGINES: &[&str] = &[
    "danbooru",
    "e621",
    "moebooru",
    "gelbooru",
    "sankaku",
    "philomena",
    "shimmie",
    "szurubooru",
    "furaffinity",
];
pub(crate) const MAX_SITES: usize = 32;
const DETECTION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
#[derive(Clone, Debug)]
pub(crate) struct Site {
    pub id: String,
    pub name: String,
    pub engine: String,
    pub base: String,
    pub username: Option<String>,
    pub key: Option<String>,
    pub cookie: Option<String>,
    pub enabled: bool,
    pub public: Value,
}
fn schema(engine: &str) -> &'static str {
    match engine {
        "danbooru" | "e621" => "username+apikey",
        "gelbooru" => "userid+apikey",
        "sankaku" => "token",
        "philomena" => "apikey-only",
        "szurubooru" => "username+apikey",
        "furaffinity" => "username+session-cookie",
        _ => "none",
    }
}
/// The site whose session GoonCave's browser can sign in to, for sites whose favorites
/// pages sit behind a browser check.
pub(crate) fn browser_site(engine: &str, base: &str) -> Option<&'static crate::browser::Site> {
    matches!(engine, "furaffinity" | "gelbooru")
        .then(|| crate::browser::site(&booru_engines::website_of(engine, base)))
        .flatten()
}
fn row(r: &Row) -> rusqlite::Result<Site> {
    let key: Option<String> = r.get("api_key")?;
    let cookie: Option<String> = r.get("session_cookie")?;
    let engine: String = r.get("engine")?;
    let base: String = r.get("base_url")?;
    let public = json!({"id":r.get::<_,String>("id")?,"name":r.get::<_,String>("name")?,"engine":engine,"baseUrl":base,
 "username":r.get::<_,Option<String>>("username")?,"hasApiKey":key.as_ref().is_some_and(|s|!s.is_empty()),"hasSessionCookie":cookie.as_ref().is_some_and(|s|!s.is_empty()),
 "isPreset":r.get::<_,bool>("is_preset")?,"presetKey":r.get::<_,Option<String>>("preset_key")?,"enabled":r.get::<_,bool>("enabled")?,
 "siteAutoSyncMidnight":r.get::<_,bool>("site_auto_sync_midnight")?,"siteReverseSyncEnabled":r.get::<_,bool>("site_reverse_sync_enabled")?,"siteAutoFavEnabled":r.get::<_,bool>("site_auto_fav_enabled")?,
 "sortOrder":r.get::<_,i64>("sort_order")?,"createdAt":r.get::<_,String>("created_at")?,"updatedAt":r.get::<_,String>("updated_at")?,
 "engineCredentialSchema":schema(&engine),"engineSupportsSessionCookie":matches!(engine.as_str(),"gelbooru"|"furaffinity"),
 "browserSignIn":browser_site(&engine,&base).map(|site|site.name)});
    let mut site = Site {
        id: r.get("id")?,
        name: r.get("name")?,
        engine,
        base: r.get("base_url")?,
        username: r.get("username")?,
        key,
        cookie,
        enabled: r.get("enabled")?,
        public,
    };
    site.public["access"] = access::offline(&site);
    Ok(site)
}
pub(crate) async fn sites(db: &Database) -> Result<Vec<Site>> {
    db.call(|c| {
        let mut s = c.prepare(
            "SELECT * FROM user_booru_sites WHERE user_id=?1 ORDER BY name COLLATE NOCASE,id LIMIT ?2",
        )?;
        let rows = s
            .query_map(params![OWNER_ID, (MAX_SITES + 1) as i64], row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if rows.len() > MAX_SITES {
            return Err(Error::Invalid(format!(
                "Use at most {MAX_SITES} booru sites."
            )));
        }
        for site in &rows {
            if !ENGINES.contains(&site.engine.as_str()) {
                return Err(Error::Storage("Unknown saved booru engine.".into()));
            }
            booru_http::url(&site.base)?;
        }
        Ok(rows)
    })
    .await
}
pub(crate) async fn site(db: &Database, id: String) -> Result<Option<Site>> {
    db.call(move |c| {
        Ok(c.query_row(
            "SELECT * FROM user_booru_sites WHERE user_id=?1 AND id=?2",
            params![OWNER_ID, id],
            row,
        )
        .optional()?)
    })
    .await
}
pub(crate) fn routes() -> Router<Database> {
    Router::new()
        .route("/booru-sites", get(list).post(create))
        .route("/booru-sites/engines", get(catalog))
        .route("/booru-sites/detect", post(detect))
        .route(
            "/booru-sites/{id}",
            axum::routing::put(update).delete(remove),
        )
        .route("/booru-sites/{id}/removal", get(removal))
        .route("/booru-sites/{id}/test", post(test))
        .route("/booru-sites/{id}/sign-in", post(sign_in))
        .merge(crate::site_tags::routes())
}
async fn list(State(db): State<Database>) -> Result<Json<Value>> {
    let mut found = sites(&db).await?;
    access::known(&db, &mut found).await?;
    Ok(Json(
        json!({"sites":found.into_iter().map(|s|s.public).collect::<Vec<_>>()}),
    ))
}
fn presets() -> Value {
    json!([
     {"key":"E621","name":"e621","engine":"e621","baseUrl":"https://e621.net"},
     {"key":"E926","name":"e926","engine":"e621","baseUrl":"https://e926.net"},
     {"key":"DANBOORU","name":"Danbooru","engine":"danbooru","baseUrl":"https://danbooru.donmai.us"},
     {"key":"GELBOORU","name":"Gelbooru","engine":"gelbooru","baseUrl":"https://gelbooru.com"},
     {"key":"RULE34","name":"Rule34","engine":"gelbooru","baseUrl":"https://api.rule34.xxx"},
     {"key":"YANDERE","name":"yande.re","engine":"moebooru","baseUrl":"https://yande.re"},
     {"key":"KONACHAN","name":"Konachan","engine":"moebooru","baseUrl":"https://konachan.com"},
     {"key":"SANKAKU","name":"Sankaku Channel","engine":"sankaku","baseUrl":"https://chan.sankakucomplex.com"},
     {"key":"IDOL_COMPLEX","name":"Idol Complex","engine":"sankaku","baseUrl":"https://idol.sankakucomplex.com"},
     {"key":"DERPIBOORU","name":"Derpibooru","engine":"philomena","baseUrl":"https://derpibooru.org"},
     {"key":"FURAFFINITY","name":"FurAffinity","engine":"furaffinity","baseUrl":"https://www.furaffinity.net"}
    ])
}
/// What an engine can do; every engine's post addresses are recognised by source matching.
fn capabilities(engine: &str) -> Value {
    json!({"favorites":crate::booru_favorites::supported(engine),"tags":true,"sourceMatch":true,"search":true,"vote":crate::booru_votes::supported(engine)})
}
async fn catalog() -> Json<Value> {
    Json(
        json!({"engines":ENGINES.iter().map(|e|json!({"type":e,"credentialSchema":schema(e),
 "defaultCapabilities":capabilities(e),
 "supportedExploreSorts":if matches!(*e,"furaffinity"|"shimmie"){vec!["new"]}else{vec!["new","hot","popular"]},
 "supportsExploreTagSearch":*e!="furaffinity","supportsSessionCookie":matches!(*e,"gelbooru"|"furaffinity"),
 "supportsRelations":matches!(*e,"e621"|"danbooru"|"gelbooru"|"moebooru"|"sankaku"),"supportsPools":matches!(*e,"e621"|"danbooru")
 })).collect::<Vec<_>>(),"presets":presets()}),
    )
}
#[cfg(test)]
mod tests;
