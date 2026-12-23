#![doc = include_str!("../README.md")]

mod http;
mod mapping;

use audible_application::{
    deadline::Deadline,
    library::details::{
        Issue, Provider,
        policy::Capabilities,
        port::{Answer, Lookup},
    },
};
use audible_domain::{
    library::metadata::identity::{Id, Identifier, Scope, Subject},
    marketplace,
};
use futures_util::{StreamExt, stream};
use std::{collections::HashMap, fmt, time::Duration};

/// The public AudioSilo Meta deployment.
pub const DEFAULT_ORIGIN: &str = "https://meta.audiosilo.app";

/// A suggested source name for `Binding::public`, or id for
/// `Selection::Custom`. Any non-blank name works. It is also the `issuer` of
/// every AudioSilo identifier in the returned records.
pub const SELECTION_ID: &str = "audiosilo";

/// The full SHA of the audible-rs commit this release is built and tested
/// against, spelled exactly as `rev` in this crate's manifest. A host must
/// use the same git URL and the same spelling (see the README).
pub const AUDIBLE_RS_REV: &str = "e46607a0a9a0980eccde77b088c9d096a39b1e39";

/// How many ASINs are looked up at once within one `lookup` call.
const CONCURRENCY: usize = 4;

/// The time allowed for opening a connection. The deadline of each call
/// still bounds every request, including this.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// What the provider can look up, for `Binding::public` or
/// `Binding::private`: Audible title ASINs scoped to a marketplace that
/// audible-rs knows, as `details::product::id` builds them.
///
/// Episodes, ISBNs and search terms are not supported.
pub fn capabilities() -> Capabilities {
    Capabilities {
        accepts: |key| title(key).is_some(),
        ..Capabilities::default()
    }
}

/// The regional title ASIN in a key, if it is one.
fn title(key: &Identifier) -> Option<(&Id, &str)> {
    let Identifier::Assigned(id) = key else {
        return None;
    };
    let Scope::Region(region) = &id.scope else {
        return None;
    };
    let known = marketplace::find(region).is_some_and(|l| l.country_code == region);
    (id.issuer == mapping::AUDIBLE
        && id.scheme == mapping::ASIN
        && id.subject == Subject::Product
        && known)
        .then_some((id, region))
}

/// An audible-rs metadata [`Provider`] backed by the AudioSilo Meta API.
///
/// For each requested title ASIN it asks `GET /api/v1/lookup?asin=…` which
/// work and recording carry the ASIN, reads the whole work with
/// `GET /api/v1/works/{id}`, and answers with that recording and the ASINs
/// and regions AudioSilo lists for it. audible-rs compares this evidence
/// with the request, so a recording not listed for the requested
/// marketplace is not used automatically (see [`RegionPolicy`]). Each
/// situation and its result are listed in the README's "Behaviour" table;
/// the mapped fields are listed in its "Field mapping" table.
///
/// The provider never sends credentials or profile data: only the requested
/// ASINs (and the work ids AudioSilo returns) reach the origin. It never
/// writes anything and never retries.
///
/// Cloning is cheap: clones share one connection pool.
///
/// # Panics
///
/// [`Provider::lookup`] must run inside a Tokio runtime with both the IO and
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

/// Which AudioSilo evidence connects an ASIN to the requested marketplace.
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
    /// Only a listing for the requested region does. Otherwise the record
    /// carries just the regions AudioSilo lists: `Binding::read` reports it
    /// with a usage that is never selected automatically (`Blocked`, or
    /// `Conflict` if the region lists other ASINs; see the README's
    /// "Results" table), and `details::get` and `Sources::read` report
    /// [`Issue::Mismatch`]. If the region lists no ASIN at all, a host can
    /// offer the recording for review with `details::display`. This is the
    /// default.
    #[default]
    Listed,
    /// As [`Listed`](Self::Listed), but also trust AudioSilo's lookup, which
    /// does not know regions, when the recording it named lists this exact
    /// ASIN only under other regions and lists no ASIN at all for the
    /// requested region. The record then links the requested product to the
    /// recording (`Evidence::path`), which audible-rs accepts as proof. With
    /// this policy the `de` request for *Der Astronaut* above is answered.
    ///
    /// AudioSilo itself does not state that link. Use
    /// [`Listed`](Self::Listed) with `details::display` to let the user decide
    /// instead.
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

    /// Which evidence connects an ASIN to a marketplace. Defaults to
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

/// The parts that ask for one ASIN, each with its requested id.
type Parts<'a> = Vec<(Id, Lookup<'a>)>;

impl AudioSilo {
    /// The work and recording AudioSilo names for an ASIN, or `None` if it
    /// proves that the catalogue does not have it.
    async fn find<'a>(
        &'a self,
        works: &http::Works<'a>,
        asin: &str,
        deadline: Deadline,
    ) -> Result<Option<mapping::Found>, http::Fail> {
        let Some(hit) = self.resolve(asin, deadline).await? else {
            return Ok(None);
        };
        let (work_id, recording_id) = mapping::hit(&hit).map_err(http::Fail::Key)?;
        let work = works.get(self, work_id, deadline).await?;
        Ok(Some(mapping::Found {
            work,
            recording_id: recording_id.to_owned(),
        }))
    }
}

#[async_trait::async_trait]
impl Provider for AudioSilo {
    /// Looks up to four ASINs at once and finishes each part as its answer
    /// arrives. Parts that ask for the same ASIN share one lookup.
    ///
    /// Returns `Err` and starts no further request when the deadline passes
    /// ([`Issue::Expired`]) or AudioSilo signals that no request can be
    /// served now ([`Issue::RateLimited`] for 429, [`Issue::Unavailable`]
    /// for 503 or a transport failure); parts finished before stay answered.
    async fn lookup(&self, parts: Vec<Lookup<'_>>, deadline: Deadline) -> Result<(), Issue> {
        let mut asins: Vec<String> = Vec::new();
        let mut waiting: Vec<Parts<'_>> = Vec::new();
        let mut known: HashMap<String, usize> = HashMap::new();
        for part in parts {
            let id = match title(part.query()) {
                None => Err(Issue::Unsupported),
                Some((id, _)) if !mapping::plausible_asin(&id.value) => Err(Issue::Invalid),
                Some((id, _)) => Ok(id.clone()),
            };
            match id {
                Err(issue) => part.finish(Err(issue))?,
                Ok(id) => {
                    let index = *known.entry(id.value.clone()).or_insert_with(|| {
                        asins.push(id.value.clone());
                        waiting.push(Vec::new());
                        asins.len() - 1
                    });
                    waiting[index].push((id, part));
                }
            }
        }

        let works = &http::Works::default();
        let asins = &asins;
        // Indices rather than `&String` keep the closure free of a
        // higher-ranked lifetime, which the `Send` check of `async_trait`
        // cannot prove.
        let mut pending =
            stream::iter(0..asins.len())
                .map(move |index| async move {
                    (index, self.find(works, &asins[index], deadline).await)
                })
                .buffer_unordered(CONCURRENCY);
        while let Some((index, found)) = pending.next().await {
            let found = match found {
                Ok(found) => Ok(found),
                Err(http::Fail::Key(issue)) => Err(issue),
                Err(http::Fail::Stop(issue)) => return Err(issue),
            };
            for (id, part) in std::mem::take(&mut waiting[index]) {
                let records = match &found {
                    Ok(Some(found)) => found.records(&id, self.region_policy, self.descriptions),
                    Ok(None) => Ok(Vec::new()),
                    Err(issue) => Err(*issue),
                };
                // Not `finish_observed`: AudioSilo's API does not show which
                // markets were assigned by default, which casts are partial or
                // which languages were taken over wrongly (see the README).
                part.finish(records.map(Answer::all))?;
            }
        }
        Ok(())
    }
}
