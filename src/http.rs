//! Requests to AudioSilo and how each response is classified.
use crate::{AudioSilo, mapping};
use audible_application::{deadline::Deadline, library::details::Issue};
use futures_util::future::{BoxFuture, FutureExt, Shared};
use reqwest::{StatusCode, Url, header};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// The most bytes read from one response body, after any decompression.
const LIMIT: usize = 2 * 1024 * 1024;

/// Why a request produced no usable document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fail {
    /// This ASIN fails; the batch goes on.
    Key(Issue),
    /// The batch stops; no further request is started.
    Stop(Issue),
}

/// A response that carried a JSON object.
enum Reply {
    /// 200 with a JSON object.
    Found(Value),
    /// 404 with AudioSilo's JSON error envelope.
    NotFound,
    /// 301 with a JSON object body, which should name the live slug.
    Moved(Value),
}

/// Validates a configured origin and returns it without a trailing slash.
pub(crate) fn origin(text: &str) -> Result<String, &'static str> {
    let url = Url::parse(text).map_err(|_| "not an absolute URL")?;
    // The parser lowercases host names and normalises IP addresses.
    let host = url.host_str().filter(|host| !host.is_empty());
    let loopback = matches!(
        host.ok_or("the URL has no host")?,
        "localhost" | "127.0.0.1" | "[::1]"
    );
    match url.scheme() {
        "https" => {}
        "http" if loopback => {}
        "http" => return Err("plain http is accepted only for a loopback host"),
        _ => return Err("the scheme must be https"),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("the URL must not contain credentials");
    }
    if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return Err("the URL must not have a path, query or fragment");
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

impl AudioSilo {
    /// `GET /api/v1/lookup?asin=…`. A JSON 404 means the ASIN is not in the
    /// catalogue: `None`.
    pub(crate) async fn resolve(
        &self,
        asin: &str,
        deadline: Deadline,
    ) -> Result<Option<Value>, Fail> {
        let url = format!("{}/api/v1/lookup", self.origin);
        match self.get(&url, Some(("asin", asin)), deadline).await? {
            Reply::Found(hit) => Ok(Some(hit)),
            Reply::NotFound => Ok(None),
            // Lookup does not take ids, so it never answers 301.
            Reply::Moved(_) => Err(Fail::Key(Issue::Unavailable)),
        }
    }

    /// `GET /api/v1/works/{id}`, following at most one 301 by its JSON body
    /// on the same origin. The work's own `id` must equal the slug fetched.
    async fn work(&self, id: String, deadline: Deadline) -> Result<Arc<Value>, Fail> {
        let mut slug = id;
        let mut moved = false;
        loop {
            let url = format!("{}/api/v1/works/{slug}", self.origin);
            match self.get(&url, None, deadline).await? {
                Reply::Found(work) => {
                    if work.get("id").and_then(Value::as_str) != Some(slug.as_str()) {
                        return Err(Fail::Key(Issue::Mismatch));
                    }
                    return Ok(Arc::new(work));
                }
                // Lookup has just named this work: a 404 means AudioSilo
                // answered from an inconsistent snapshot.
                Reply::NotFound => return Err(Fail::Key(Issue::Unavailable)),
                Reply::Moved(_) if moved => return Err(Fail::Key(Issue::Unavailable)),
                Reply::Moved(body) => {
                    let target = body.get("redirect").and_then(Value::as_str);
                    slug = target
                        .filter(|s| mapping::plausible_slug(s))
                        .ok_or(Fail::Key(Issue::Malformed))?
                        .to_owned();
                    moved = true;
                }
            }
        }
    }

    /// One GET, bounded by the deadline from sending to the end of the body.
    async fn get(
        &self,
        url: &str,
        query: Option<(&str, &str)>,
        deadline: Deadline,
    ) -> Result<Reply, Fail> {
        let remaining = deadline.remaining().ok_or(Fail::Stop(Issue::Expired))?;
        let mut request = self
            .client
            .get(url)
            .header(header::ACCEPT, "application/json");
        if let Some(pair) = query {
            request = request.query(&[pair]);
        }
        let result = tokio::time::timeout(remaining, exchange(request)).await;
        if deadline.has_passed() {
            return Err(Fail::Stop(Issue::Expired));
        }
        result.unwrap_or(Err(Fail::Stop(Issue::Expired)))
    }
}

async fn exchange(request: reqwest::RequestBuilder) -> Result<Reply, Fail> {
    // Connection failures and timeouts other than the deadline mean
    // AudioSilo cannot be reached now, for this key or any other.
    let mut response = request
        .send()
        .await
        .map_err(|_| Fail::Stop(Issue::Unavailable))?;
    match response.status() {
        StatusCode::OK => {
            if !json(&response) {
                return Err(Fail::Key(Issue::Malformed));
            }
            let body = read(&mut response)
                .await?
                .ok_or(Fail::Key(Issue::Malformed))?;
            object(&body)
                .map(Reply::Found)
                .ok_or(Fail::Key(Issue::Malformed))
        }
        StatusCode::NOT_FOUND => {
            // Only AudioSilo's own error envelope proves absence. Any other
            // 404, such as an HTML page from a misconfigured origin, does not.
            let envelope = json(&response)
                && read(&mut response)
                    .await?
                    .and_then(|body| object(&body))
                    .is_some_and(|doc| doc.get("error").is_some_and(Value::is_string));
            if envelope {
                Ok(Reply::NotFound)
            } else {
                Err(Fail::Key(Issue::Unavailable))
            }
        }
        StatusCode::MOVED_PERMANENTLY => read(&mut response)
            .await?
            .and_then(|body| object(&body))
            .map(Reply::Moved)
            .ok_or(Fail::Key(Issue::Unavailable)),
        // The adapter sent a request AudioSilo cannot read.
        StatusCode::BAD_REQUEST => Err(Fail::Key(Issue::Malformed)),
        // Rate limited, or no data loaded yet: every further request would
        // fail the same way. Retry-After is not honoured; the host decides.
        StatusCode::TOO_MANY_REQUESTS => Err(Fail::Stop(Issue::RateLimited)),
        StatusCode::SERVICE_UNAVAILABLE => Err(Fail::Stop(Issue::Unavailable)),
        _ => Err(Fail::Key(Issue::Unavailable)),
    }
}

fn json(response: &reqwest::Response) -> bool {
    response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .get(..16)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("application/json"))
        })
}

fn object(body: &[u8]) -> Option<Value> {
    serde_json::from_slice::<Value>(body)
        .ok()
        .filter(Value::is_object)
}

/// The body, or `None` if it exceeds [`LIMIT`].
async fn read(response: &mut reqwest::Response) -> Result<Option<Vec<u8>>, Fail> {
    if response
        .content_length()
        .is_some_and(|length| length > LIMIT as u64)
    {
        return Ok(None);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| Fail::Stop(Issue::Unavailable))?
    {
        if body.len() + chunk.len() > LIMIT {
            return Ok(None);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Some(body))
}

type Pending<'a> = Shared<BoxFuture<'a, Result<Arc<Value>, Fail>>>;

/// The work documents of one `lookup` call, so several editions of one work
/// fetch it once, even when their lookups finish at the same time.
#[derive(Default)]
pub(crate) struct Works<'a> {
    pending: Mutex<HashMap<String, Pending<'a>>>,
}

impl<'a> Works<'a> {
    pub(crate) async fn get(
        &self,
        source: &'a AudioSilo,
        id: &str,
        deadline: Deadline,
    ) -> Result<Arc<Value>, Fail> {
        let pending = {
            let mut map = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            map.entry(id.to_owned())
                .or_insert_with(|| source.work(id.to_owned(), deadline).boxed().shared())
                .clone()
        };
        pending.await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn zero() -> Duration {
        Duration::ZERO
    }

    #[test]
    fn origins() {
        let ok = |text: &str, expected: &str| assert_eq!(origin(text).as_deref(), Ok(expected));
        ok("https://meta.audiosilo.app", "https://meta.audiosilo.app");
        ok("https://meta.audiosilo.app/", "https://meta.audiosilo.app");
        ok(
            "https://mirror.example:8443/",
            "https://mirror.example:8443",
        );
        ok("http://127.0.0.1:8080", "http://127.0.0.1:8080");
        ok("http://localhost:1/", "http://localhost:1");
        ok("http://[::1]:9/", "http://[::1]:9");
        for bad in [
            "",
            "meta.audiosilo.app",
            "http://meta.audiosilo.app",
            "http://10.0.0.1",
            "ftp://meta.audiosilo.app",
            "https://meta.audiosilo.app/api",
            "https://meta.audiosilo.app//",
            "https://meta.audiosilo.app/?x=1",
            "https://meta.audiosilo.app/#x",
            "https://user:pw@meta.audiosilo.app",
            "file:///etc/passwd",
        ] {
            assert!(origin(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn passed_deadline_starts_no_request() {
        // Port 9 on loopback: a request would fail as Unavailable, not Expired.
        let source = AudioSilo::builder()
            .origin("http://127.0.0.1:9")
            .build()
            .unwrap();
        let deadline = Deadline::new(Duration::ZERO, zero);
        assert_eq!(
            source.resolve("B012345678", deadline).await.err(),
            Some(Fail::Stop(Issue::Expired))
        );
    }
}
