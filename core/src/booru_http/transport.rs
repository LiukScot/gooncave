//! The shared HTTP transport every booru request goes through: pacing, retries and size limits.

use super::*;

pub(crate) const NOT_FOUND: &str =
    "The post or API address was not found. Check the site address in Accounts.";
#[derive(Clone, Default)]
pub(crate) struct Transport {
    #[cfg(test)]
    pub allow_loopback: bool,
}
impl Transport {
    pub(super) fn loopback_allowed(&self) -> bool {
        #[cfg(test)]
        if self.allow_loopback {
            return true;
        }
        local_sites_allowed()
    }
    pub fn media_url(&self, raw: &str) -> Result<Url> {
        if self.loopback_allowed() {
            if let Ok(url) = Url::parse(raw) {
                if url.scheme() == "http"
                    && url.host_str() == Some("127.0.0.1")
                    && url.username().is_empty()
                    && url.password().is_none()
                {
                    return Ok(url);
                }
            }
        }
        url(raw)
    }
    pub async fn write(
        &self,
        target: Url,
        headers: HeaderMap,
        method: reqwest::Method,
        body: Option<String>,
    ) -> Result<reqwest::Response> {
        if let Some(error) = pausing(&target) {
            return Err(error);
        }
        if method == reqwest::Method::GET && body.is_none() {
            if let Some(response) = browse(&target, &headers).await? {
                return Ok(response);
            }
        }
        let client = self.client(&target).await?;
        let has_content_type = headers.contains_key(reqwest::header::CONTENT_TYPE);
        for attempt in 0.. {
            pace(&target).await;
            // The site may have started a pause while this request waited.
            if let Some(error) = pausing(&target) {
                return Err(error);
            }
            let mut request = client
                .request(method.clone(), target.clone())
                .headers(headers.clone());
            if let Some(body) = &body {
                if !has_content_type {
                    request = request.header(
                        reqwest::header::CONTENT_TYPE,
                        "application/x-www-form-urlencoded",
                    );
                }
                request = request.body(body.clone());
            }
            // A lost response may follow a successful write; never repeat a mutation automatically.
            let sent = Instant::now();
            let response = request.send().await.map_err(|_| remote("The site's answer was interrupted. Check the post on the original site before retrying."))?;
            note_response(&target, &response, sent);
            // A CAPTCHA means the site did not run the write, so sending it again is safe. A 429
            // is not sent again here: the site is pausing (see `pausing`).
            let limited = response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS;
            match paused(&response) {
                Some(error) => match RETRY_DELAYS.get(attempt).filter(|_| !limited) {
                    Some(&delay) => tokio::time::sleep(Duration::from_secs(delay)).await,
                    None => return Err(error),
                },
                None => return Ok(response),
            }
        }
        unreachable!("the loop returns once the retries are spent")
    }
    pub(crate) async fn client(&self, url: &Url) -> Result<Client> {
        let host = url
            .host_str()
            .ok_or_else(|| remote("The site address has no host."))?;
        let port = url.port_or_known_default().unwrap_or(443);
        #[cfg(test)]
        let key = format!("{host}:{port}:{}", self.allow_loopback);
        #[cfg(not(test))]
        let key = format!("{host}:{port}");
        let clients = CLIENTS.get_or_init(Default::default);
        if let Some((built, client)) = clients.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
            if built.elapsed() < CLIENT_LIFETIME {
                return Ok(client.clone());
            }
        }
        let addrs: Vec<SocketAddr> = tokio::time::timeout(
            TIMEOUT,
            tokio::net::lookup_host((host.trim_matches(['[', ']']), port)),
        )
        .await
        .map_err(|_| {
            remote("The site's address lookup timed out. Check your connection and try again.")
        })?
        .map_err(|_| remote("The site could not be reached. Check your connection and try again."))?
        .collect();
        let allowed = |ip: IpAddr| public_ip(ip) || (ip.is_loopback() && self.loopback_allowed());
        if addrs.is_empty() || addrs.iter().any(|a| !allowed(a.ip())) {
            return Err(remote(
                "The site points to a local or private address. Choose a public booru.",
            ));
        }
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .timeout(TIMEOUT)
            .read_timeout(TIMEOUT)
            .connect_timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .resolve_to_addrs(host, &addrs)
            .build()
            .map_err(|_| remote("The secure connection could not be initialized."))?;
        let mut clients = clients.lock().unwrap_or_else(|p| p.into_inner());
        clients.retain(|_, (built, _)| built.elapsed() < CLIENT_LIFETIME);
        if clients.len() >= MAX_CLIENTS {
            clients.clear();
        }
        clients.insert(key, (Instant::now(), client.clone()));
        Ok(client)
    }
    /// A file or response of any size: it goes on while its data keeps coming.
    pub async fn download(&self, target: Url, headers: HeaderMap) -> Result<reqwest::Response> {
        Ok(self
            .fetch(target, headers, false, LONGEST_DOWNLOAD)
            .await?
            .0)
    }
    /// [`Self::get`], taking at most `total`; with `limited`, each attempt also takes one of the shared network slots,
    /// returned with the response so it stays taken while the body downloads. A wait between
    /// attempts gives the slot back, or a site asking for a pause would stall every other one.
    pub(super) async fn fetch(
        &self,
        mut target: Url,
        headers: HeaderMap,
        limited: bool,
        total: Duration,
    ) -> Result<(reqwest::Response, Option<SemaphorePermit<'static>>)> {
        if let Some(error) = pausing(&target) {
            return Err(error);
        }
        if let Some(response) = browse(&target, &headers).await? {
            return Ok((checked(response).await?, None));
        }
        // The engine fetches one file at a time from a hidden page, so a grid of thumbnails
        // queues for seconds; it is needed only while the host shows Cloudflare's check.
        if let Some(site) = crate::browser::get().and_then(|_| crate::browser::media_site(&target))
        {
            let client = self.client(&target).await?;
            let ask = || {
                client
                    .get(target.clone())
                    .headers(headers.clone())
                    .timeout(total)
                    .send()
            };
            let mut answer = ask().await;
            if let Ok(response) = &answer {
                if response.status().is_server_error() && paused(response).is_none() {
                    eprintln!(
                        "[developer] {}'s file host has a problem of its own ({}), so GoonCave asks it once more",
                        site.name,
                        response.status().as_u16()
                    );
                    tokio::time::sleep(Duration::from_secs(RETRY_DELAYS[0])).await;
                    answer = ask().await;
                }
            }
            match answer {
                Ok(response)
                    if paused(&response).is_none()
                        && answered_by_host(response.status().as_u16()) =>
                {
                    return Ok((checked(response).await?, None));
                }
                Err(error) if error.is_timeout() => {
                    eprintln!(
                        "[developer] {}'s file host did not answer GoonCave in time (connection: {})",
                        site.name,
                        error.is_connect()
                    );
                    return Err(remote(
                        "The site took too long to answer. Try again later.",
                    ));
                }
                Ok(response) => eprintln!(
                    "[developer] {}'s file host answered {} to GoonCave (cf-mitigated: {}), so its browser fetches the file",
                    site.name,
                    response.status().as_u16(),
                    response.headers().get("cf-mitigated").is_some()
                ),
                Err(error) => eprintln!(
                    "[developer] {}'s file host did not answer GoonCave (connection: {}), so its browser fetches the file",
                    site.name,
                    error.is_connect()
                ),
            }
        }
        if let Some(response) = browse_file(&target).await? {
            return Ok((checked(response).await?, None));
        }
        let original = target.clone();
        for redirect in 0..=4 {
            let client = self.client(&target).await?;
            for attempt in 0..=RETRY_DELAYS.len() {
                let slot = if limited {
                    Some(
                        SLOTS
                            .get_or_init(|| Semaphore::new(NETWORK_CONCURRENCY))
                            .acquire()
                            .await
                            .map_err(|_| remote("The request was cancelled."))?,
                    )
                } else {
                    None
                };
                pace(&target).await;
                // The site may have started a pause while this request waited for a slot.
                if let Some(error) = pausing(&target) {
                    return Err(error);
                }
                let sent = Instant::now();
                let response = client
                    .get(target.clone())
                    .headers(headers.clone())
                    .timeout(total)
                    .send()
                    .await
                    .map_err(|_| {
                        remote(
                            "The site could not be reached. Check your connection and try again.",
                        )
                    })?;
                note_response(&target, &response, sent);
                // Cloudflare in front of FurAffinity's image hosts refuses a burst of
                // thumbnails with 403 for a short while.
                let refused_burst = response.status().as_u16() == 403
                    && target
                        .host_str()
                        .is_some_and(|host| host.ends_with(".furaffinity.net"))
                    && !crate::browser::serves(&target);
                let delay = RETRY_DELAYS.get(attempt).copied();
                // A 429 is not asked again here: the site is pausing (see `pausing`).
                let checked_again = paused(&response).is_some()
                    && response.status() != reqwest::StatusCode::TOO_MANY_REQUESTS;
                if let Some(delay) = delay.filter(|_| checked_again || refused_burst) {
                    let wait = response
                        .headers()
                        .get("retry-after")
                        .and_then(|h| h.to_str().ok())
                        .and_then(|h| h.parse::<u64>().ok())
                        .map_or(delay, |seconds| seconds.min(10));
                    drop(slot);
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                    continue;
                }
                if response.status().is_redirection() {
                    if redirect == 4 {
                        return Err(remote(
                            "The site redirected too many times. Check its address.",
                        ));
                    }
                    let location = response
                        .headers()
                        .get(LOCATION)
                        .and_then(|h| h.to_str().ok())
                        .ok_or_else(|| remote("The site returned an incomplete redirect."))?;
                    let next = target
                        .join(location)
                        .map_err(|_| remote("The site returned an invalid redirect."))?;
                    if next.origin() != original.origin()
                        || !next.username().is_empty()
                        || next.password().is_some()
                    {
                        return Err(remote("The site redirected to another address. Update its address in Accounts and try again."));
                    }
                    target = next;
                    break;
                }
                if let Some(error) = paused(&response) {
                    return Err(error);
                }
                return Ok((checked(response).await?, slot));
            }
        }
        Err(remote("The site could not complete the request."))
    }
    pub async fn bytes(&self, target: Url, headers: HeaderMap, max: usize) -> Result<Vec<u8>> {
        let (mut response, _slot) = self.fetch(target, headers, true, TIMEOUT).await?;
        if response.content_length().is_some_and(|n| n > max as u64) {
            return Err(remote("The site's response exceeds the supported size."));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| remote("The download was interrupted. Try again."))?
        {
            if bytes.len() + chunk.len() > max {
                return Err(remote("The site's response exceeds the supported size."));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
    pub async fn json(&self, target: Url, headers: HeaderMap) -> Result<serde_json::Value> {
        serde_json::from_slice(&self.bytes(target, headers, MAX_API_BYTES).await?).map_err(|_| {
            remote("The site returned an unexpected response. Check its engine in Accounts.")
        })
    }
    pub async fn text(&self, target: Url, headers: HeaderMap) -> Result<String> {
        String::from_utf8(self.bytes(target, headers, MAX_API_BYTES).await?)
            .map_err(|_| remote("The site returned an unreadable page."))
    }
}
