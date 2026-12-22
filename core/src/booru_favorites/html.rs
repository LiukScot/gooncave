//! Reading favorites from a site's HTML pages.

use super::*;

pub(super) fn web(site: &Site, path: &str) -> Result<Url> {
    Url::parse(&engines::website(site))
        .and_then(|u| u.join(path))
        .map_err(|_| remote("Check the site's address in Accounts."))
}
pub(super) fn selector(s: &str) -> Selector {
    Selector::parse(s).unwrap()
}
/// The first favorite of the page a Gelbooru page link opens. The address is in `href`, or in a
/// script beside it.
fn linked_page(link: &scraper::ElementRef) -> Option<usize> {
    ["href", "onclick"].into_iter().find_map(|name| {
        let (_, pid) = link.value().attr(name)?.split_once("pid=")?;
        let end = pid.find(|c: char| !c.is_ascii_digit()).unwrap_or(pid.len());
        pid[..end].parse().ok()
    })
}
pub(crate) fn html_page(
    site: &Site,
    target: &Url,
    html: &str,
) -> Result<(Vec<String>, Option<Url>)> {
    let doc = Html::parse_document(html);
    let fa = site.engine == "furaffinity";
    if html.to_ascii_lowercase().contains("cf-chl-")
        || html.to_ascii_lowercase().contains("just a moment")
        || (fa
            && (doc.select(&selector("#pageid-favorites")).next().is_none()
                || doc.select(&selector("#gallery-favorites")).next().is_none()))
        || (!fa && !html.to_ascii_lowercase().contains("favorites"))
    {
        return Err(remote("The site did not return its favorites list. Open the site to complete browser verification, then save a fresh session in Accounts."));
    }
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    let mut next = None;
    if fa {
        for figure in doc.select(&selector("#gallery-favorites figure[id^='sid-']")) {
            let id = engines::id(&json!(figure
                .value()
                .attr("id")
                .unwrap()
                .trim_start_matches("sid-")))?;
            if seen.insert(id.clone()) {
                ids.push(id);
            }
        }
    }
    if fa {
        for form in doc.select(&selector("form[action]")) {
            let action = form.value().attr("action").unwrap();
            if !action.ends_with("/next") {
                continue;
            }
            let url = target
                .join(action)
                .map_err(|_| remote("The site returned an invalid favorites cursor."))?;
            if url.origin() != target.origin()
                || !url.username().is_empty()
                || url.password().is_some()
                || !url.path().starts_with("/favorites/")
            {
                return Err(remote(
                    "The site returned an unsafe favorites cursor. Sync stopped safely.",
                ));
            }
            next = Some(url);
        }
    }
    for a in doc.select(&selector("a[href]")) {
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let Ok(url) = target.join(href) else {
            continue;
        };
        if url.origin() != target.origin() || !url.username().is_empty() || url.password().is_some()
        {
            continue;
        }
        let q: std::collections::HashMap<_, _> = url.query_pairs().collect();
        let post = if fa {
            url.path()
                .strip_prefix("/view/")
                .map(|s| s.trim_end_matches('/').to_owned())
        } else if q.get("page").is_some_and(|s| s == "post")
            && q.get("s").is_some_and(|s| s == "view")
        {
            q.get("id").map(|s| s.to_string())
        } else {
            None
        };
        if let Some(id) = post {
            let id = engines::id(&json!(id))?;
            if seen.insert(id.clone()) {
                ids.push(id);
            }
        }
        if fa
            && url.path().starts_with("/favorites/")
            && (a.text().collect::<String>().to_lowercase().contains("next")
                || a.value().attr("rel") == Some("next"))
        {
            next = Some(url);
        }
    }
    let start: usize = target
        .query_pairs()
        .find(|(key, _)| key == "pid")
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    let links = selector("#paginator a");
    let mut pages = doc.select(&links).peekable();
    // Past the last page the list is empty and links only to the pages before it.
    let past_end = start > 0 && pages.peek().is_some();
    if !fa && pages.any(|link| linked_page(&link).is_some_and(|pid| pid > start)) {
        let mut url = target.clone();
        let kept: Vec<_> = target
            .query_pairs()
            .filter(|(key, _)| key != "pid")
            .collect();
        url.query_pairs_mut()
            .clear()
            .extend_pairs(kept)
            .append_pair("pid", &(start + PAGE_SIZE).to_string());
        next = Some(url);
    }
    if ids.len() > PAGE_SIZE * 2 {
        return Err(remote("The favorites page exceeded the supported size."));
    }
    // A page whose posts were all deleted is empty too, and links to the next one.
    if !fa && ids.is_empty() && next.is_none() && !past_end {
        let text = doc
            .root_element()
            .text()
            .collect::<String>()
            .to_ascii_lowercase();
        if ![
            "no favorites",
            "no favourites",
            "no posts found",
            "no posts were found",
            "don't have any favorites",
            "no images",
        ]
        .iter()
        .any(|phrase| text.contains(phrase))
        {
            return Err(remote("The site did not confirm an empty favorites list. Check the original site's favorites page, then retry sync."));
        }
    }
    Ok((ids, next))
}
