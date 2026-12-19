#![doc = include_str!("../README.md")]

mod http;
mod mapping;

use audible_application::{
    deadline::Deadline,
    library::details::{Answers, Issue, Key, Provider, Record},
};
use audible_domain::marketplace::Locale;
use futures_util::{StreamExt, stream};
use std::{fmt, time::Duration};

/// The public AudioSilo Meta deployment.
pub const DEFAULT_ORIGIN: &str = "https://meta.audiosilo.app";

/// A suggested id for binding the provider with
/// `Selection::Custom(SELECTION_ID.into())`. Any non-blank id works.
pub const SELECTION_ID: &str = "audiosilo";

/// The audible-rs revision this release is built and tested against, spelled
/// exactly as `rev` in this crate's manifest. A host must use the same git
/// URL and the same spelling (see the README).
pub const AUDIBLE_RS_REV: &str = "797911b";

/// How many keys are looked up at once within one `fetch` call.
const CONCURRENCY: usize = 4;

/// The time allowed for opening a connection. The deadline of each call
/// still bounds every request, including this.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// An audible-rs metadata [`Provider`] backed by the AudioSilo Meta API.
///
/// For each requested title ASIN it asks `GET /api/v1/lookup?asin=…` which
/// work and recording carry the ASIN, reads the whole work with
/// `GET /api/v1/works/{id}`, and answers only if that recording lists the
/// ASIN for the requested marketplace (see [`RegionPolicy`]). Each situation
/// and the [`Issue`] it produces are listed in the README's "Behaviour"
/// table; the mapped fields are listed in its "Field mapping" table.
///
/// The provider never sends credentials or profile data: only the requested
/// ASINs (and the work ids AudioSilo returns) reach the origin. It never
/// writes anything and never retries.
///
/// Cloning is cheap: clones share one connection pool.
///
/// # Panics
///
/// [`Provider::fetch`] must run inside a Tokio runtime with both the IO and
/// the time driver enabled (for example built with `enable_all()`); Tokio
/// panics otherwise.
#[derive(Clone, Debug)]
pub struct AudioSilo {
    client: reqwest::Client,
    origin: String,
    descriptions: bool,
    region_policy: RegionPolicy,
}

impl AudioSilo {
    /// A provider for [`DEFAULT_ORIGIN`] with the default settings; the same
    /// as `AudioSilo::builder().build()`.
    ///
    /// # Errors
    ///
    /// Fails if the HTTP client cannot be created, for example when the TLS
    /// backend cannot load the platform's certificate verifier.
    pub fn new() -> Result<Self, BuildError> {
        Self::builder().build()
    }

    /// A [`Builder`] with the default settings.
    pub fn builder() -> Builder {
        Builder::default()
    }
}

/// Which AudioSilo region listings prove that an ASIN belongs to the
/// requested marketplace.
///
/// AudioSilo lists each recording's ASINs per region, using the same codes
/// as audible-rs's `Locale::country_code` (`us`, `uk`, `de`, …). Its region
/// lists can be incomplete. For example, the German edition of
/// *Der Astronaut* (ASIN `3837155668`, language `de`) was listed only under
/// `uk` and `us` when this adapter was written, so a request in the `de`
/// marketplace finds no `de` listing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegionPolicy {
    /// The recording must list the ASIN under the requested marketplace's
    /// region. Otherwise the answer is [`Issue::Mismatch`]. This is the
    /// default.
    #[default]
    Listed,
    /// As [`Listed`](Self::Listed), but also accept the recording that
    /// AudioSilo's lookup named when it lists this exact ASIN only under
    /// other regions and lists no ASIN at all for the requested region. A
    /// recording that lists a different ASIN for the requested region is
    /// still rejected. With this policy the `de` request for *Der Astronaut*
    /// above is answered.
    Unlisted,
}

/// Settings for an [`AudioSilo`] provider. Created by
/// [`AudioSilo::builder`]; every setting has a default.
#[derive(Clone, Debug)]
pub struct Builder {
    origin: String,
    user_agent: String,
    descriptions: bool,
    region_policy: RegionPolicy,
}

impl Default for Builder {
    fn default() -> Self {
        Self {
            origin: DEFAULT_ORIGIN.into(),
            user_agent: concat!("audiosilo-adapter/", env!("CARGO_PKG_VERSION")).into(),
            descriptions: true,
            region_policy: RegionPolicy::default(),
        }
    }
}

impl Builder {
    /// The AudioSilo deployment to query, such as a mirror. Defaults to
    /// [`DEFAULT_ORIGIN`].
    ///
    /// [`build`](Self::build) requires an `https` URL with a host and
    /// nothing after it but an optional `/`. Plain `http` is accepted only
    /// for `localhost`, `127.0.0.1` and `[::1]`, for tests.
    pub fn origin(mut self, origin: impl Into<String>) -> Self {
        self.origin = origin.into();
        self
    }

    /// The `User-Agent` header of every request. Defaults to
    /// `audiosilo-adapter/<version>`.
    pub fn user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = user_agent.into();
        self
    }

    /// Whether to map the work's `description` into `Fields::description`.
    /// Defaults to `true`.
    ///
    /// The mapped text is the core work record's `description`, which
    /// AudioSilo's API documents as part of the CC0-1.0 record
    /// (community-written, never a publisher blurb). AudioSilo's separate
    /// CC BY-SA 4.0 `community_description` is never read. Pass `false` to
    /// leave `description` unset, for example to show no community-written
    /// text at all, or to avoid relying on AudioSilo's licence labelling.
    pub fn descriptions(mut self, descriptions: bool) -> Self {
        self.descriptions = descriptions;
        self
    }

    /// Which region listings are accepted. Defaults to
    /// [`RegionPolicy::Listed`].
    pub fn region_policy(mut self, region_policy: RegionPolicy) -> Self {
        self.region_policy = region_policy;
        self
    }

    /// Validates the settings and creates the provider and its HTTP client.
    /// The client follows no redirects.
    ///
    /// # Errors
    ///
    /// Fails if the origin is not acceptable (see [`origin`](Self::origin)),
    /// if the user agent is not a valid header value, or if the HTTP client
    /// cannot be created.
    pub fn build(self) -> Result<AudioSilo, BuildError> {
        let origin = http::origin(&self.origin).map_err(BuildError::origin)?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(self.user_agent)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|_| BuildError {
                message:
                    "the HTTP client could not be created (is the user agent a valid header value?)"
                        .into(),
            })?;
        Ok(AudioSilo {
            client,
            origin,
            descriptions: self.descriptions,
            region_policy: self.region_policy,
        })
    }
}

/// Why [`Builder::build`] (or [`AudioSilo::new`]) failed.
#[derive(Debug)]
pub struct BuildError {
    message: String,
}

impl BuildError {
    fn origin(reason: &str) -> Self {
        Self {
            message: format!("invalid AudioSilo origin: {reason}"),
        }
    }
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BuildError {}

/// The outcome of one key: `Err` stops the whole batch with that issue,
/// `Ok` is the row to record.
type Answer = Result<Result<Record, Issue>, Issue>;

impl AudioSilo {
    async fn answer<'a>(
        &'a self,
        works: &http::Works<'a>,
        market: Locale,
        key: &Key,
        deadline: Deadline,
    ) -> Answer {
        if deadline.has_passed() {
            return Err(Issue::Expired);
        }
        if key.is_episode() {
            // AudioSilo does not establish episode identity or parentage.
            return Ok(Err(Issue::Mismatch));
        }
        if !mapping::plausible_asin(key.asin()) {
            return Ok(Err(Issue::Invalid));
        }
        let hit = match self.lookup(key.asin(), deadline).await {
            Ok(hit) => hit,
            Err(http::Fail::Key(issue)) => return Ok(Err(issue)),
            Err(http::Fail::Stop(issue)) => return Err(issue),
        };
        let (work_id, recording_id) = match mapping::hit(&hit) {
            Ok(ids) => ids,
            Err(issue) => return Ok(Err(issue)),
        };
        let work = match works.get(self, work_id, deadline).await {
            Ok(work) => work,
            Err(http::Fail::Key(issue)) => return Ok(Err(issue)),
            Err(http::Fail::Stop(issue)) => return Err(issue),
        };
        let found = mapping::Found {
            work: &work,
            recording_id,
        };
        Ok(found.record(
            key.asin(),
            market.country_code,
            self.region_policy,
            self.descriptions,
        ))
    }
}

#[async_trait::async_trait]
impl Provider for AudioSilo {
    /// Looks up to four keys at once and records each answer as it
    /// completes. Returns `Err` and starts no further request when the
    /// deadline passes ([`Issue::Expired`]) or AudioSilo signals that the
    /// whole batch cannot be served ([`Issue::Unavailable`]: 429, 503 or a
    /// transport failure); rows recorded before stay.
    async fn fetch(
        &self,
        market: Locale,
        keys: &[Key],
        answers: &mut Answers,
        deadline: Deadline,
    ) -> Result<(), Issue> {
        let works = http::Works::default();
        let works = &works;
        // Indices rather than `&Key` keep the closure free of a higher-ranked
        // lifetime, which the `Send` check of `async_trait` cannot prove.
        let mut pending = stream::iter(0..keys.len())
            .map(move |index| async move {
                let key = &keys[index];
                (key, self.answer(works, market, key, deadline).await)
            })
            .buffer_unordered(CONCURRENCY);
        while let Some((key, answer)) = pending.next().await {
            answers.record(market, key.clone(), answer?)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use audible_domain::marketplace::require;

    fn zero() -> Duration {
        Duration::ZERO
    }

    /// The path `fetch` takes for every key. audible-rs's `get` refuses a
    /// deadline that has already passed before it calls the provider, so
    /// only a direct call reaches this guard.
    #[tokio::test]
    async fn answer_with_a_passed_deadline_starts_no_request() {
        // Port 9 on loopback: a request would fail as Unavailable, not Expired.
        let source = AudioSilo::builder()
            .origin("http://127.0.0.1:9")
            .build()
            .unwrap();
        let works = http::Works::default();
        let key = Key::Title("B012345678".into());
        let deadline = Deadline::new(Duration::ZERO, zero);
        let answer = source
            .answer(&works, require("us").unwrap(), &key, deadline)
            .await;
        assert_eq!(answer, Err(Issue::Expired));
    }
}
