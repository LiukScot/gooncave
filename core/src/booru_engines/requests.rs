//! Requests to each booru engine: searches, single posts, tags and login checks.

use super::*;

pub(super) fn gel_auth(site: &Site, url: &mut Url) {
    url.query_pairs_mut()
        .append_pair("page", "dapi")
        .append_pair("s", "post")
        .append_pair("q", "index");
    if let Some(key) = &site.key {
        url.query_pairs_mut().append_pair("api_key", key);
    }
    if let Some(username) = &site.username {
        url.query_pairs_mut().append_pair("user_id", username);
    }
}
/// Which of `names` find posts on a Danbooru site: tags with posts and active aliases.
pub(crate) async fn danbooru_tags_with_posts(
    t: &Transport,
    site: &Site,
    names: &[String],
) -> Result<std::collections::HashSet<String>> {
    let mut found = std::collections::HashSet::new();
    for chunk in names.chunks(100) {
        let list = chunk.join(",");
        let mut tags = endpoint(site, "/tags.json")?;
        tags.query_pairs_mut()
            .append_pair("search[name_comma]", &list)
            .append_pair("only", "name,post_count")
            .append_pair("limit", "1000");
        let mut aliases = endpoint(site, "/tag_aliases.json")?;
        aliases
            .query_pairs_mut()
            .append_pair("search[antecedent_name_comma]", &list)
            .append_pair("search[status]", "active")
            .append_pair("only", "antecedent_name")
            .append_pair("limit", "1000");
        let (tags, aliases) = tokio::join!(
            t.json(tags, headers(site, false)?),
            t.json(aliases, headers(site, false)?)
        );
        let malformed = || booru_http::remote("Danbooru returned an unexpected tag list.");
        for tag in tags?.as_array().ok_or_else(malformed)? {
            if tag["post_count"].as_i64().is_some_and(|n| n > 0) {
                found.insert(tag["name"].as_str().ok_or_else(malformed)?.to_owned());
            }
        }
        for alias in aliases?.as_array().ok_or_else(malformed)? {
            found.insert(
                alias["antecedent_name"]
                    .as_str()
                    .ok_or_else(malformed)?
                    .to_owned(),
            );
        }
    }
    Ok(found)
}
/// Asks for XML: Rule34's JSON lacks `created_at`, so its posts would carry the date of their
/// last edit. Rule34 answers an empty body when a search has no results, and sometimes by
/// mistake: one retry, then no results.
pub(super) async fn gel_search(t: &Transport, site: &Site, url: Url) -> Result<Value> {
    for attempt in 1..=2 {
        let text = t.text(url.clone(), headers(site, false)?).await?;
        if text.trim().is_empty() {
            continue;
        }
        let parsed = if text.trim_start().starts_with('<') {
            xml_posts(&text)
        } else {
            serde_json::from_str(&text).map_err(|_| booru_http::remote(UNEXPECTED_POSTS))
        };
        match parsed {
            Ok(v) => return Ok(v),
            Err(_) if attempt == 1 => {}
            Err(e) => return Err(e),
        }
    }
    Ok(json!([]))
}
const UNEXPECTED_POSTS: &str =
    "The site returned an unexpected response. Check its engine in Accounts.";
/// Rule34 and Gelbooru answer a search without a key with "Missing authentication".
pub(crate) const NEEDS_KEY: &str =
    "The site needs your User ID and API key to search. Add them to this site in Accounts.";
fn refused(reason: &str) -> Error {
    if reason.contains("Missing authentication") {
        return booru_http::remote(NEEDS_KEY);
    }
    booru_http::remote(format!(
        "The site refused the search: {}",
        reason.chars().take(200).collect::<String>()
    ))
}
/// A post list as XML (Gelbooru, Shimmie), in the `{"post": [...]}` shape of Gelbooru's JSON.
/// Rule34 and Shimmie put each field in an attribute of `<post>`, Gelbooru in a child element.
/// A `<response>` refusal fails with the site's reason.
pub(super) fn xml_posts(xml: &str) -> Result<Value> {
    use quick_xml::{events::Event, Reader};
    let malformed = || booru_http::remote(UNEXPECTED_POSTS);
    let mut reader = Reader::from_str(xml);
    let mut posts = Vec::new();
    let mut root = false;
    let mut post: Option<serde_json::Map<String, Value>> = None;
    let mut field: Option<String> = None;
    let mut refusal: Option<String> = None;
    loop {
        match reader.read_event().map_err(|_| malformed())? {
            Event::Start(e) if post.is_some() => {
                field = Some(e.name().as_ref().to_owned());
            }
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == "posts" => root = true,
            // Gelbooru refuses with `<response reason="…"/>`, Rule34 with `<error>…</error>`.
            Event::Start(e) | Event::Empty(e) if !root && e.name().as_ref() == "response" => {
                refusal =
                    gel_attributes(&e).and_then(|a| a.get("reason")?.as_str().map(str::to_owned));
            }
            Event::Start(e) if !root && e.name().as_ref() == "error" => {
                refusal = Some(String::new())
            }
            Event::Text(text) if !root && refusal.is_some() => {
                refusal
                    .get_or_insert_default()
                    .push_str(&text.xml10_content());
            }
            Event::Start(e) if e.name().as_ref() == "post" => {
                post = Some(gel_attributes(&e).ok_or_else(malformed)?);
            }
            Event::Empty(e) if e.name().as_ref() == "post" => {
                posts.push(Value::Object(gel_attributes(&e).ok_or_else(malformed)?));
            }
            // Entities arrive as events of their own, between the pieces of text around them.
            Event::Text(text) => gel_append(&mut post, &field, &text.xml10_content()),
            Event::CData(text) => gel_append(&mut post, &field, &text.xml10_content()),
            Event::GeneralRef(e) => {
                let name = e.xml10_content();
                let resolved = match e.resolve_char_ref().map_err(|_| malformed())? {
                    Some(c) => c.to_string(),
                    None => quick_xml::escape::resolve_predefined_entity(&name)
                        .ok_or_else(malformed)?
                        .to_owned(),
                };
                gel_append(&mut post, &field, &resolved);
            }
            Event::End(e) if e.name().as_ref() == "post" => {
                posts.extend(post.take().map(Value::Object));
                field = None;
            }
            Event::End(_) => field = None,
            Event::Eof => break,
            _ => {}
        }
        if posts.len() > 100 {
            return Err(booru_http::remote(
                "The site returned more posts than requested.",
            ));
        }
    }
    if !root {
        return Err(
            match refusal.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
                Some(reason) => refused(reason),
                None => malformed(),
            },
        );
    }
    Ok(json!({ "post": posts }))
}
fn gel_append(
    post: &mut Option<serde_json::Map<String, Value>>,
    field: &Option<String>,
    text: &str,
) {
    if let (Some(p), Some(name)) = (post.as_mut(), field.as_ref()) {
        let value = p.entry(name.clone()).or_insert_with(|| json!(""));
        *value = json!(format!("{}{text}", value.as_str().unwrap_or_default()));
    }
}
fn gel_attributes(e: &quick_xml::events::BytesStart) -> Option<serde_json::Map<String, Value>> {
    let mut p = serde_json::Map::new();
    for a in e.attributes() {
        let a = a.ok()?;
        let value = a
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .ok()?;
        p.insert(a.key.as_ref().to_owned(), json!(value));
    }
    Some(p)
}
/// When the post was uploaded, in Unix seconds: `created_at`, or `change` on a list without it.
fn gel_uploaded_at(p: &Value) -> Option<i64> {
    let at = timestamp(fallback(&p["created_at"], &p["change"]));
    OffsetDateTime::parse(at.as_str()?, &Rfc3339)
        .ok()
        .map(OffsetDateTime::unix_timestamp)
}
pub(super) async fn gel_window(t: &Transport, site: &Site, s: &Search) -> Result<Vec<String>> {
    let period = if s.sort == "hot" {
        let today = OffsetDateTime::now_utc().date();
        Some((today - time::Duration::days(1), today))
    } else {
        period(s)
    };
    let Some((start, end)) = period else {
        return Ok(vec![]);
    };
    let mut url = endpoint(site, "/index.php")?;
    gel_auth(site, &mut url);
    url.query_pairs_mut().append_pair("limit", "1");
    let newest = gel_search(t, site, url.clone()).await?;
    let newest = entries(site, &newest)?.first().copied().ok_or_else(|| {
        booru_http::remote("The site's upload rate could not be measured for this period.")
    })?;
    let newest_id = newest["id"]
        .as_i64()
        .or_else(|| newest["id"].as_str().and_then(|s| s.parse().ok()))
        .ok_or_else(|| booru_http::remote("The site's upload rate could not be measured."))?;
    let newest_at = gel_uploaded_at(newest).ok_or_else(|| {
        booru_http::remote(
            "The site did not report upload times. Choose New or an all-time search.",
        )
    })?;
    url.query_pairs_mut()
        .append_pair("tags", &format!("id:<{}", newest_id - ID_RATE_SAMPLE_SPAN));
    let older = gel_search(t, site, url).await?;
    let older = entries(site, &older)?.first().copied().ok_or_else(|| {
        booru_http::remote("The site's upload rate could not be measured for this period.")
    })?;
    let older_id = older["id"]
        .as_i64()
        .or_else(|| older["id"].as_str().and_then(|s| s.parse().ok()))
        .ok_or_else(|| booru_http::remote("Invalid upload rate sample."))?;
    let older_at =
        gel_uploaded_at(older).ok_or_else(|| booru_http::remote("Invalid upload rate sample."))?;
    if newest_id <= older_id || newest_at <= older_at {
        return Err(booru_http::remote(
            "The site's upload times cannot describe this period. Choose New or all time.",
        ));
    }
    let rate = (newest_id - older_id) as f64 / (newest_at - older_at) as f64;
    let estimate = |time: i64| {
        ((newest_id as f64) - (newest_at - time) as f64 * rate)
            .round()
            .max(0.) as i64
    };
    let mut tags = vec![format!(
        "id:>{}",
        estimate(
            start
                .with_hms(0, 0, 0)
                .unwrap()
                .assume_utc()
                .unix_timestamp()
        )
    )];
    let ceiling = (end + time::Duration::days(1))
        .with_hms(0, 0, 0)
        .unwrap()
        .assume_utc()
        .unix_timestamp();
    if ceiling < OffsetDateTime::now_utc().unix_timestamp() {
        tags.push(format!("id:<{}", estimate(ceiling)));
    }
    Ok(tags)
}
/// Whether [`Search::before`] pages this site by post ID (e621 and Danbooru `page=b<id>`,
/// Gelbooru `id:<N`), so posts added on top do not shift the pages below.
pub(crate) fn pages_by_id(site: &Site) -> bool {
    matches!(site.engine.as_str(), "e621" | "danbooru" | "gelbooru")
}
/// The tags that ask the site for `s.sort` over its period. Hot on Moebooru and Szurubooru is
/// their best scored over the last day.
pub(super) async fn sort_tags(
    t: &Transport,
    site: &Site,
    s: &Search,
    period: Option<(Date, Date)>,
) -> Result<Vec<String>> {
    let engine = site.engine.as_str();
    Ok(match (s.sort.as_str(), engine) {
        ("hot", "e621" | "danbooru") => vec!["order:rank".into()],
        ("hot", "sankaku") => vec!["order:popular".into()],
        ("hot", "moebooru" | "szurubooru") => {
            let today = OffsetDateTime::now_utc().date();
            best_scored(engine, Some((today - time::Duration::days(1), today)))
        }
        ("popular", "e621" | "danbooru" | "moebooru" | "sankaku" | "szurubooru") => {
            best_scored(engine, period)
        }
        ("hot" | "popular", "gelbooru") => {
            let mut tags = vec!["sort:score".into()];
            tags.extend(gel_window(t, site, s).await?);
            tags
        }
        _ => Vec::new(),
    })
}
/// An engine's own words for its best scored posts, within `period` when there is one.
fn best_scored(engine: &str, period: Option<(Date, Date)>) -> Vec<String> {
    let order = match engine {
        "sankaku" => "order:popular",
        "szurubooru" => "sort:score",
        _ => "order:score",
    };
    let mut tags = vec![order.to_owned()];
    if let Some((a, b)) = period {
        tags.push(if engine == "szurubooru" {
            format!("creation-time:{a}..{b}")
        } else {
            date_tag(a, b)
        });
    }
    tags
}
pub(super) fn moebooru_categories(post: &mut Value, response: &Value) -> Result<()> {
    if let Some(metadata) = response.get("tags") {
        let metadata = metadata
            .as_object()
            .filter(|m| m.len() <= 10_000)
            .ok_or_else(|| booru_http::remote("The site returned malformed tag categories."))?;
        for entry in post["tags"].as_array_mut().unwrap() {
            if let Some(category) = metadata.get(entry["tag"].as_str().unwrap()) {
                let category = category.as_str().ok_or_else(|| {
                    booru_http::remote("The site returned malformed tag categories.")
                })?;
                entry["category"] =
                    json!(if ["general", "artist", "copyright", "character", "meta"]
                        .contains(&category)
                    {
                        category
                    } else {
                        "general"
                    });
            }
        }
    }
    Ok(())
}
/// The listing path of an engine's post search.
pub(super) fn search_path(engine: &str) -> Result<&'static str> {
    Ok(match engine {
        "e621" | "danbooru" => "/posts.json",
        "moebooru" => "/post.json",
        "gelbooru" => "/index.php",
        "sankaku" => "/posts",
        "philomena" => "/api/v1/json/search/images",
        "szurubooru" => "/api/posts/",
        "shimmie" => "/api/danbooru/find_posts/index.xml",
        _ => return Err(booru_http::remote("Unknown engine.")),
    })
}
/// The page parameter of a tag-search engine: Gelbooru counts `pid` from 0 and pages by ID
/// through its tags, e621 and Danbooru page by ID as `b<id>`, the others count pages from 1.
pub(super) fn page_param(engine: &str, s: &Search) -> (&'static str, String) {
    match (engine, s.before) {
        ("gelbooru", Some(_)) => ("pid", "0".into()),
        ("gelbooru", None) => ("pid", (s.page - 1).to_string()),
        ("e621" | "danbooru", Some(id)) => ("page", format!("b{id}")),
        _ => ("page", s.page.to_string()),
    }
}
/// Philomena's query: the tags joined with AND, within the sort's dates, and its sort field.
pub(super) fn philomena_query(s: &Search, period: Option<(Date, Date)>) -> (String, &'static str) {
    let q = if s.tags.is_empty() {
        "*".into()
    } else {
        s.tags.join(" AND ")
    };
    let (dates, field) = match s.sort.as_str() {
        "hot" => {
            let today = OffsetDateTime::now_utc().date();
            (
                Some((today - time::Duration::days(1), today)),
                "wilson_score",
            )
        }
        "popular" => (period, "score"),
        _ => (None, "created_at"),
    };
    let q = dates.map_or(q.clone(), |(a, b)| {
        format!("({q}) AND created_at.gte:{a} AND created_at.lte:{b}")
    });
    (q, field)
}
/// FurAffinity's browse page, the only listing it has.
async fn fa_search(t: &Transport, site: &Site, s: &Search) -> Result<Vec<Value>> {
    if !s.tags.is_empty() {
        return Err(booru_http::remote(
            "FurAffinity does not support tag search in Explore.",
        ));
    }
    let path = if s.page == 1 {
        "/browse/".into()
    } else {
        format!("/browse/{}/", s.page)
    };
    let html = t
        .text(endpoint(site, &path)?, headers(site, false)?)
        .await?;
    crate::explore::fa_listing(site, &html)
}
/// Adds the search to `url` in the engine's own query parameters.
fn search_query(
    site: &Site,
    s: &Search,
    url: &mut Url,
    tags: &[String],
    period: Option<(Date, Date)>,
) {
    match site.engine.as_str() {
        "philomena" => {
            let (q, field) = philomena_query(s, period);
            url.query_pairs_mut()
                .append_pair("q", &q)
                .append_pair("sd", "desc")
                .append_pair("sf", field)
                .append_pair("per_page", &s.limit.to_string())
                .append_pair("page", &s.page.to_string());
        }
        "szurubooru" => {
            url.query_pairs_mut()
                .append_pair("query", &tags.join(" "))
                .append_pair("offset", &((s.page - 1) * s.limit).to_string())
                .append_pair("limit", &s.limit.to_string());
        }
        engine => {
            if engine == "gelbooru" {
                gel_auth(site, url);
            }
            let (name, page) = page_param(engine, s);
            url.query_pairs_mut()
                .append_pair("tags", &tags.join(" "))
                .append_pair("limit", &s.limit.to_string())
                .append_pair(name, &page);
        }
    }
}
pub(crate) async fn search(t: &Transport, site: &Site, s: &Search) -> Result<Vec<Value>> {
    if matches!(site.engine.as_str(), "shimmie" | "furaffinity") && s.sort != "new" {
        return Err(booru_http::remote(
            "This site supports only New in Explore.",
        ));
    }
    if site.engine == "furaffinity" {
        return fa_search(t, site, s).await;
    }
    let mut tags = s.tags.clone();
    let period = period(s);
    tags.extend(sort_tags(t, site, s, period).await?);
    let path = search_path(&site.engine)?;
    if let Some(id) = s
        .before
        .filter(|_| pages_by_id(site) && site.engine == "gelbooru")
    {
        tags.push(format!("id:<{id}"));
    }
    let mut url = endpoint(site, path)?;
    if site.engine == "e621" {
        // API v2 sends tags without their categories unless asked.
        url.query_pairs_mut().append_pair("mode", "extended");
    }
    if site.engine == "moebooru" {
        url.query_pairs_mut()
            .append_pair("api_version", "2")
            .append_pair("include_tags", "1");
    }
    search_query(site, s, &mut url, &tags, period);
    if site.engine == "shimmie" {
        let xml = t.text(url, headers(site, false)?).await?;
        return shimmie(site, &xml);
    }
    let v = if site.engine == "gelbooru" {
        gel_search(t, site, url).await?
    } else {
        t.json(url, headers(site, false)?).await?
    };
    entries(site, &v)?
        .into_iter()
        .map(|p| {
            let mut post = normalize(site, p)?;
            if site.engine == "moebooru" {
                moebooru_categories(&mut post, &v)?;
            }
            Ok(post)
        })
        .collect()
}
/// How many posts `s` finds on `site`, on engines that say: Gelbooru and Rule34 with the post
/// list (`<posts count>`), Danbooru through `/counts/posts.json`. `None` elsewhere, and when the
/// site gives no number.
pub(crate) async fn total(t: &Transport, site: &Site, s: &Search) -> Result<Option<u64>> {
    if !matches!(site.engine.as_str(), "gelbooru" | "danbooru") {
        return Ok(None);
    }
    let mut tags = s.tags.clone();
    tags.extend(sort_tags(t, site, s, period(s)).await?);
    if site.engine == "danbooru" {
        let mut url = endpoint(site, "/counts/posts.json")?;
        url.query_pairs_mut().append_pair("tags", &tags.join(" "));
        let v = t.json(url, headers(site, false)?).await?;
        return Ok(v["counts"]["posts"].as_u64());
    }
    let mut url = endpoint(site, "/index.php")?;
    gel_auth(site, &mut url);
    url.query_pairs_mut()
        .append_pair("tags", &tags.join(" "))
        .append_pair("limit", "1");
    Ok(xml_count(&t.text(url, headers(site, false)?).await?))
}
/// The `count` attribute of a Gelbooru XML post list's `<posts>`.
pub(super) fn xml_count(xml: &str) -> Option<u64> {
    use quick_xml::{events::Event, Reader};
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == "posts" => {
                return gel_attributes(&e)?.get("count")?.as_str()?.parse().ok();
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}
pub(super) fn shimmie(site: &Site, xml: &str) -> Result<Vec<Value>> {
    let posts = xml_posts(xml)?;
    posts["post"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| normalize(site, p))
        .collect()
}
pub(super) type PostRead = Arc<tokio::sync::OnceCell<Result<Option<Value>>>>;
pub(super) type PostReadKey = (String, String, String);
pub(super) static E621_READS: OnceLock<Mutex<HashMap<PostReadKey, PostRead>>> = OnceLock::new();

/// Ends a read's place in `E621_READS`, also when the app stops waiting for the answer.
pub(super) struct ForgetRead {
    pub(super) key: PostReadKey,
    pub(super) read: PostRead,
}
impl Drop for ForgetRead {
    fn drop(&mut self) {
        let mut reads = E621_READS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if reads
            .get(&self.key)
            .is_some_and(|r| Arc::ptr_eq(r, &self.read))
        {
            reads.remove(&self.key);
        }
    }
}

pub(super) fn shared_failure(error: &Error) -> Error {
    match error {
        Error::Refused { code, message } => Error::Refused {
            code,
            message: message.clone(),
        },
        Error::Invalid(message) => Error::Invalid(message.clone()),
        other => booru_http::remote(other.to_string()),
    }
}

/// A post as e621 sends it, deleted ones included; `None` when it does not exist.
///
/// Callers asking while a read is under way share its answer or failure: e621 answers one
/// request at a time, so a detail view asking three times waits three turns. A later read
/// asks again, to see a new favorite or vote.
pub(crate) async fn e621_post(t: &Transport, site: &Site, safe: &str) -> Result<Option<Value>> {
    let key = (site.id.clone(), site.base.clone(), safe.to_owned());
    let read = E621_READS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry(key.clone())
        .or_default()
        .clone();
    let _forget = ForgetRead {
        key,
        read: read.clone(),
    };
    let answer = read
        .get_or_init(|| async {
            let mut url = endpoint(site, &format!("/posts/{safe}.json"))?;
            url.query_pairs_mut().append_pair("mode", "extended");
            match t.json(url, headers(site, false)?).await {
                // API v1 wraps the post; v2 sends it bare.
                Ok(v) => match v.get("post") {
                    Some(post) if post.is_object() => Ok(Some(post.clone())),
                    None if v.get("id").is_some() => Ok(Some(v)),
                    _ => Err(booru_http::remote(
                        "e621 sent an unexpected answer. Try again.",
                    )),
                },
                Err(error) if booru_http::is_not_found(&error) => Ok(None),
                Err(error) => Err(error),
            }
        })
        .await;
    match answer {
        Ok(post) => Ok(post.clone()),
        Err(error) => Err(shared_failure(error)),
    }
}

pub(crate) async fn single(t: &Transport, site: &Site, remote_id: &str) -> Result<Option<Value>> {
    let safe = id(&json!(remote_id))?;
    if site.engine == "e621" {
        return match e621_post(t, site, &safe).await? {
            Some(p) if p["flags"]["deleted"] != json!(true) => normalize(site, &p).map(Some),
            _ => Ok(None),
        };
    }
    if site.engine == "furaffinity" {
        let html = t
            .text(
                endpoint(site, &format!("/view/{safe}/"))?,
                headers(site, false)?,
            )
            .await?;
        return crate::explore::fa_submission(site, &safe, &html).map(Some);
    }
    if site.engine == "philomena" || site.engine == "szurubooru" {
        let path = if site.engine == "philomena" {
            format!("/api/v1/json/images/{safe}")
        } else {
            format!("/api/post/{safe}")
        };
        let p = t
            .json(endpoint(site, &path)?, headers(site, false)?)
            .await?;
        return normalize(
            site,
            if site.engine == "philomena" {
                &p["image"]
            } else {
                &p
            },
        )
        .map(Some);
    }
    let s = Search {
        tags: vec![format!("id:{safe}")],
        limit: 1,
        ..Default::default()
    };
    Ok(search(t, site, &s)
        .await?
        .into_iter()
        .find(|p| p["remoteId"] == safe))
}
pub(crate) async fn by_ids(t: &Transport, site: &Site, ids: &[String]) -> Result<Vec<Value>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    if !matches!(site.engine.as_str(), "e621" | "danbooru") {
        return Err(booru_http::remote("This site does not support pool pages."));
    }
    let s = Search {
        tags: vec![format!("id:{}", ids.join(","))],
        limit: ids.len(),
        ..Default::default()
    };
    let posts = search(t, site, &s).await?;
    Ok(ids
        .iter()
        .filter_map(|id| posts.iter().find(|p| p["remoteId"] == *id).cloned())
        .collect())
}
pub(crate) async fn probe(t: &Transport, site: &Site) -> Result<bool> {
    let result = search(
        t,
        site,
        &Search {
            limit: 1,
            ..Default::default()
        },
    )
    .await?;
    // Engine-specific fields prevent the shared Danbooru route from detecting e621 as Danbooru.
    if let Some(p) = result.first() {
        return Ok(match site.engine.as_str() {
            "danbooru" => p["tags"].as_array().is_some_and(|a| !a.is_empty()),
            "e621" => p["poolIds"].is_array(),
            _ => true,
        });
    }
    Ok(false)
}

pub(super) fn authenticated_page(engine: &str, html: &str) -> bool {
    let document = scraper::Html::parse_document(html);
    // Rule34 logs out through a form, the other engines through a link.
    let targets = scraper::Selector::parse("a[href], form[action]").unwrap();
    document.select(&targets).any(|target| {
        let element = target.value();
        let href = element
            .attr("href")
            .or_else(|| element.attr("action"))
            .unwrap();
        if engine == "furaffinity" {
            href.starts_with("/fav/") || href.starts_with("/unfav/")
        } else {
            Url::parse("https://example.org/")
                .unwrap()
                .join(href)
                .is_ok_and(|url| {
                    let query: std::collections::HashMap<_, _> = url.query_pairs().collect();
                    query.get("s").is_some_and(|s| s == "login")
                        && query.get("code").is_some_and(|code| code == "01")
                })
        }
    })
}

pub(crate) async fn check_cookie(t: &Transport, site: &Site, posts: &[Value]) -> Result<()> {
    let target = if site.engine == "furaffinity" {
        let id = posts
            .first()
            .and_then(|p| p["remoteId"].as_str())
            .ok_or_else(|| {
                booru_http::remote("The site returned no post to check the session. Try again.")
            })?;
        endpoint(site, &format!("/view/{id}/"))?
    } else {
        let mut url = Url::parse(&website(site))
            .map_err(|_| Error::Invalid("Check the site address in Accounts.".into()))?
            .join("index.php")
            .map_err(|_| Error::Invalid("Check the site address in Accounts.".into()))?;
        url.query_pairs_mut()
            .append_pair("page", "account")
            .append_pair("s", "home");
        url
    };
    let html = t.text(target, web_headers(site)?).await?;
    if authenticated_page(&site.engine, &html) {
        Ok(())
    } else {
        Err(booru_http::remote(
            "The session is expired or incomplete. Sign in again or save a fresh cookie in Accounts.",
        ))
    }
}
