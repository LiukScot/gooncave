//! Searching the followed tags on each site and reading the new posts.

use super::*;

/// Where one search of one site has got to. `below` is the ID of the oldest post read; `page`
/// is the next page on sites that page by number or by link (FurAffinity). Posts on that page
/// with an ID of `below` or higher were read already; on sites whose IDs are not numbers,
/// `skip` counts the posts of that page already read instead.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Position {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) page: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) below: Option<u64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) skip: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) done: bool,
}
pub(super) fn is_zero(n: &usize) -> bool {
    *n == 0
}
/// The searches the feed of `site` reads: one per batch of [`site_searches`], or one for the
/// FurAffinity inbox, which holds the watched artists' posts.
pub(crate) fn site_queries(searches: &[String], absent: &[usize], site: &Site) -> Vec<Vec<String>> {
    if site.engine == "furaffinity" {
        return vec![vec![]];
    }
    let searches = searches
        .iter()
        .enumerate()
        .filter(|(i, _)| !absent.contains(i))
        .map(|(_, s)| s.clone())
        .collect::<Vec<_>>();
    let mut queries = Vec::new();
    let mut start = 0;
    while !searches.is_empty() {
        let (query, next, wrapped) = batch(&searches, start, batch_size(site));
        queries.push(query);
        if wrapped {
            break;
        }
        start = next;
    }
    queries
}
/// The searches of a Danbooru site, by index in `searches`, whose tag has no posts there and is
/// no alias. Free accounts search two tags at a time, so each pair costs a request on every feed
/// page; most followed artists of other sites have no tag there. A tag that gets its first post
/// joins the feed within a day. When the lookup fails, every search is read.
pub(crate) async fn absent_searches(
    db: &Database,
    t: &Transport,
    site: &Site,
    searches: &[String],
) -> Vec<usize> {
    let plain = |s: &str| {
        !s.chars().any(|c| c.is_whitespace() || c == ':' || c == '*') && !s.starts_with(['-', '~'])
    };
    if site.engine != "danbooru" {
        return vec![];
    }
    let mut names = searches
        .iter()
        .filter(|s| plain(s))
        .map(|s| s.to_lowercase())
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    if names.is_empty() {
        return vec![];
    }
    let key = format!("tags-with-posts:{}:{}", site.id, names.join(" "));
    let (held, held_site) = (t.clone(), site.clone());
    let known = crate::cache::remember(
        db,
        &key,
        crate::cache::Keep::Revalidate(crate::cache::DAY),
        move || async move {
            Ok(json!(
                booru_engines::danbooru_tags_with_posts(&held, &held_site, &names).await?
            ))
        },
    )
    .await
    .and_then(|v| {
        serde_json::from_value::<HashSet<String>>(v)
            .map_err(|_| Error::Storage("A cached tag list is damaged.".into()))
    });
    let known = match known {
        Ok(known) => known,
        Err(e) => {
            eprintln!(
                "[developer] {}: subscribed tags not checked, every search is read: {e}",
                site.name
            );
            return vec![];
        }
    };
    searches
        .iter()
        .enumerate()
        .filter(|(_, s)| plain(s) && !known.contains(&s.to_lowercase()))
        .map(|(i, _)| i)
        .collect()
}
/// The saved searches, then each followed artist, then `pool:ID` for each pool followed on the
/// site. `batch` sends a `pool:` search alone, since it contains `:`.
pub(crate) fn site_searches(
    tags: &[String],
    artists: &[String],
    pools: &[store::PoolSubscription],
    site: &Site,
) -> Vec<String> {
    tags.iter()
        // A leading `-` or `~` would turn the name into an exclusion or an OR on the boorus.
        .chain(artists.iter().filter(|a| !a.starts_with(['-', '~'])))
        .cloned()
        .chain(
            pools
                .iter()
                .filter(|p| p.site_id == site.id)
                .map(|p| format!("pool:{}", p.pool_id)),
        )
        .collect()
}
pub(super) fn batch(tags: &[String], start: usize, size: usize) -> (Vec<String>, usize, bool) {
    if tags.is_empty() {
        return (vec![], 0, false);
    }
    let start = start % tags.len();
    let expression = |s: &str| {
        s.chars().any(char::is_whitespace) || s.contains(':') || s.starts_with(['-', '~'])
    };
    let limit = if expression(&tags[start]) {
        1
    } else {
        size.min(tags.len())
    };
    let mut result = Vec::new();
    while result.len() < limit {
        let tag = &tags[(start + result.len()) % tags.len()];
        if !result.is_empty() && expression(tag) {
            break;
        }
        result.push(tag.clone());
    }
    let count = result.len();
    (
        result,
        (start + count) % tags.len(),
        start + count >= tags.len(),
    )
}
/// How many subscribed tags one query can ask for: engines without a verified OR get one.
pub(super) fn batch_size(site: &Site) -> usize {
    match site.engine.as_str() {
        "e621" => 40,
        "danbooru" => 2,
        "gelbooru" if booru_engines::website(site) == "https://rule34.xxx" => 20,
        _ => 1,
    }
}
pub(super) fn any_of(site: &Site, tags: Vec<String>) -> Vec<String> {
    if tags.len() < 2 {
        return tags;
    }
    match site.engine.as_str() {
        "e621" | "danbooru" => tags.into_iter().map(|s| format!("~{s}")).collect(),
        // Rule34 answers `{a ~ b}` and `~a ~b` with no posts and no error.
        "gelbooru" => vec![format!("( {} )", tags.join(" ~ "))],
        _ => tags,
    }
}
/// Searches read at once across all sites.
pub(crate) const PARALLEL_SEARCHES: usize = 8;
/// Searches read at once on one site: e621 allows about two requests a second; Danbooru about
/// ten, and a sync asks it the most, since it searches two tags at a time.
pub(crate) fn parallel_searches(site: &Site) -> usize {
    if site.engine == "danbooru" {
        4
    } else {
        2
    }
}
/// Pages one read may pass when every post on them was read already.
pub(super) const MAX_SKIPPED_PAGES: usize = 3;

/// One search's next posts, newest first, without those already read.
pub(crate) struct Read {
    pub(crate) posts: Vec<Value>,
    /// Whether the site may have older posts than these.
    pub(super) more: bool,
    /// The page these posts came from, and the one after it, on sites that page by number or link.
    pub(super) page: Option<String>,
    pub(super) next: Option<String>,
    /// Posts of `page` left out by [`Position::skip`].
    pub(super) skipped: usize,
}
impl Read {
    /// Where the search carries on after these posts, which are all taken.
    pub(crate) fn after(&self, at: &Position) -> Position {
        let last = self.posts.last();
        let mut next = Position {
            page: self.page.clone(),
            below: last.and_then(post_id).or(at.below),
            // Without a numeric ID only the count of posts read marks the place.
            skip: if last.is_some_and(|p| post_id(p).is_none()) || self.posts.is_empty() {
                self.skipped + self.posts.len()
            } else {
                0
            },
            done: !self.more,
        };
        if let Some(page) = &self.next {
            next.page = Some(page.clone());
            next.skip = 0;
        }
        next
    }
}
pub(crate) fn post_id(post: &Value) -> Option<u64> {
    post["remoteId"].as_str()?.parse().ok()
}
/// The page of `query` after `at`, newest first.
pub(crate) async fn read(
    t: &Transport,
    site: &Site,
    query: &[String],
    at: &Position,
) -> Result<Read> {
    let by_id = booru_engines::pages_by_id(site);
    let mut page = at.page.clone();
    for pass in 0..=MAX_SKIPPED_PAGES {
        let (raw, more, next) = if site.engine == "furaffinity" {
            let (posts, next) = remote::page(t, site, page.as_deref()).await?;
            (posts, next.is_some(), next)
        } else {
            let number = match &page {
                None => 1,
                Some(p) => p
                    .parse::<usize>()
                    .map_err(|_| Error::Storage("A saved feed position is damaged.".into()))?,
            };
            if number > MAX_PAGE {
                return Err(crate::booru_http::remote(
                    "The feed reached the site's pagination limit. Narrow your subscribed searches.",
                ));
            }
            let posts = booru_engines::search(
                t,
                site,
                &Search {
                    tags: any_of(site, query.to_vec()),
                    page: number,
                    limit: PAGE_SIZE,
                    before: at.below.filter(|_| by_id),
                    ..Search::default()
                },
            )
            .await?;
            let more = posts.len() >= PAGE_SIZE;
            (
                posts,
                more,
                (more && !by_id).then(|| (number + 1).to_string()),
            )
        };
        let skipped = if pass == 0 { at.skip.min(raw.len()) } else { 0 };
        // A page that moved since it was read repeats posts already read.
        let posts = raw
            .into_iter()
            .skip(skipped)
            .filter(|p| {
                at.below
                    .is_none_or(|below| post_id(p).is_none_or(|id| id < below))
            })
            .collect::<Vec<_>>();
        if posts.is_empty() && next.is_some() {
            page = next;
            continue;
        }
        return Ok(Read {
            posts,
            more,
            page,
            next,
            skipped,
        });
    }
    // Pages that moved since the search was read: carry on after them, so the next read starts
    // further down instead of reading the same pages again.
    Ok(Read {
        posts: vec![],
        more: true,
        page: page.clone(),
        next: page,
        skipped: 0,
    })
}
/// Seconds since 1970 of `createdAt`, or None when the post has no readable date.
pub(crate) fn posted(post: &Value) -> Option<i64> {
    post["createdAt"]
        .as_str()
        .and_then(|s| {
            time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()
        })
        .map(|d| d.unix_timestamp())
}
/// One search's dates, never rising, so each search stays a run in the feed: a post dated
/// after the one above it, or after `above` (the last post read from the search), takes that
/// date, and a post without a date takes the date above it, or below it at the top of the page.
/// A page without any date sorts first. Some sites date a post by its last edit (Rule34's
/// `change`, FurAffinity's thumbnail), which a later post ID shows to be too late.
pub(crate) fn run_dates(posts: &[Value], above: Option<i64>) -> Vec<i64> {
    let first = posts
        .iter()
        .find_map(posted)
        .map_or(above.unwrap_or(i64::MAX), |d| above.map_or(d, |a| d.min(a)));
    let mut last = first;
    posts
        .iter()
        .map(|p| {
            last = posted(p).map_or(last, |d| d.min(last));
            last
        })
        .collect()
}
/// Adds to `subscriptions.siteHits` the booru sites where the saved posts match a search, for
/// the filter in Settings.
pub(crate) async fn record_site_hits(
    db: &Database,
    sites: &[Site],
    tags: &[String],
    artists: &[String],
    posts: &[(usize, Value)],
) -> Result<()> {
    let entries = tags.iter().chain(artists).cloned().collect::<Vec<_>>();
    let held = tags.to_vec();
    let renamed = db.call(move |c| aliases(c, &held)).await?;
    let mut found = HashSet::new();
    for (index, post) in posts {
        let site = &sites[*index];
        if site.engine == "furaffinity" {
            continue;
        }
        let post_tags: HashSet<String> = post["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t["tag"].as_str().map(crate::tags::normalize))
            .collect();
        let matches = |entry: &String| {
            matches_search(entry, &post_tags)
                || renamed
                    .get(entry)
                    .is_some_and(|now| post_tags.contains(now))
        };
        for entry in entries.iter().filter(|e| matches(e)) {
            found.insert((entry.clone(), site.id.clone()));
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    db.call(move |c| {
        let mut hits = store::site_hits(c)?;
        let before = hits.clone();
        for (entry, site) in found {
            let sites = hits.entry(entry).or_default();
            if !sites.contains(&site) {
                sites.push(site);
            }
        }
        if hits != before {
            store::save_site_hits(c, &hits)?;
        }
        Ok(())
    })
    .await
}
