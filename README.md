# audiosilo-adapter

A metadata provider for [audible-rs](https://github.com/mkb79/audible-rs)
that reads the [AudioSilo Meta](https://meta.audiosilo.app) catalogue. Given
title ASINs and an Audible marketplace, it looks up the matching AudioSilo
recording and returns its descriptive fields (title, credits, series, runtime,
…) as an audible-rs `Record`, together with the evidence for the match.

This is a third-party crate. It is not affiliated with or endorsed by Audible,
AudioSilo or the audible-rs project. It reads public catalogue data only: it
never accesses an Audible account and never changes library records.

## Status and compatibility

Experimental. audible-rs's clean-architecture rewrite has pre-release
interfaces, and this crate follows one pinned revision of it.

| audiosilo-adapter | audible-rs rev | audible-rs version | AudioSilo API |
|---|---|---|---|
| 0.3.0 | `e46607a` (`Provider::lookup`) | 0.1.0-alpha.13 | v1 (OpenAPI 1.0.0) |
| 0.2.0 | `baf3ef9` (`Provider::lookup`) | 0.1.0-alpha.13 | v1 (OpenAPI 1.0.0) |
| 0.1.0 | `797911b` (`Provider::fetch`) | 0.1.0-alpha.13 | v1 (OpenAPI 1.0.0) |

Tested on stable Rust only; no minimum supported Rust version is declared.

## Requirements

- Read access to the audible-rs clean-architecture rewrite. At the pinned
  revision it is hosted only at
  `https://gitlab.hackitall.de/mkb79/audible-rs-clean-architecture.git`,
  which requires a login; the public GitHub repository does not contain it.
  Without access, Cargo cannot fetch the dependency and the crate does not
  build. With a token, for example:

  ```sh
  export CARGO_NET_GIT_FETCH_WITH_CLI=true
  git config --global url."https://oauth2:${TOKEN}@gitlab.hackitall.de/".insteadOf "https://gitlab.hackitall.de/"
  ```

- A Tokio runtime with the IO and time drivers enabled (for example
  `tokio::runtime::Builder::new_current_thread().enable_all()`). Without
  them, Tokio panics on the first request.

## Installation

```toml
[dependencies]
audible-application = { git = "https://gitlab.hackitall.de/mkb79/audible-rs-clean-architecture.git", rev = "e46607a0a9a0980eccde77b088c9d096a39b1e39" }
audible-domain = { git = "https://gitlab.hackitall.de/mkb79/audible-rs-clean-architecture.git", rev = "e46607a0a9a0980eccde77b088c9d096a39b1e39" }
audiosilo-adapter = { git = "https://github.com/H2OKing89/audiosilo-adapter.git", tag = "v0.3.0" }
tokio = { version = "1", features = ["rt"] }
```

These two core crates are all a host needs. A host built on the `audible-rs`
facade adds it with the same URL and `rev`.

The GitHub repository is a mirror of the project's own GitLab server, which is
not reachable from every country. It has the same commits and tags. Please
report problems as GitHub issues.

Pin the adapter to a tag, and pick the tag whose `AUDIBLE_RS_REV` matches
your audible-rs `rev` (see the compatibility table). An unpinned git
dependency follows the default branch, so a later `cargo update` could move
the adapter to another audible-rs revision and cause the error described
below.

`tokio` is for the runtime in the usage example (`rt-multi-thread` works
too). The adapter already enables Tokio's timer, and reqwest its IO; the
runtime must still switch both drivers on with `enable_all()`.

## Matching your audible-rs version

Cargo identifies a git dependency by its URL *and* the exact `rev` string.
A short and a full SHA name the same commit but are two different sources, so
Cargo would build two copies of `audible_application`, and the adapter would
not implement *your* copy's `Provider` trait. The symptom is:

```text
error[E0277]: the trait bound `AudioSilo: Provider` is not satisfied
note: there are multiple different versions of crate `audible_application` in the dependency graph
```

Write the dependency exactly as above: the same URL and the full SHA (also
exported as `audiosilo_adapter::AUDIBLE_RS_REV`).

To build against a local checkout (or, untested, another revision), patch the
crates to one path in your top-level `Cargo.toml`:

```toml
[patch."https://gitlab.hackitall.de/mkb79/audible-rs-clean-architecture.git"]
audible-application = { path = "../audible-rs/src/application" }
audible-domain = { path = "../audible-rs/src/domain" }
```

A host that uses the facade patches `audible-rs` to the same checkout too. A
`[patch]` that points at the same git URL with another `rev` is rejected by
Cargo; use a path.

## Usage

AudioSilo needs no account, so bind it as a public source and read titles
with a deadline on the host's monotonic clock.

```rust,no_run
use audible_application::{
    deadline::Deadline,
    library::details::{Key, Provider, flow::Binding, get},
};
use audible_domain::marketplace::require;
use audiosilo_adapter::{AudioSilo, SELECTION_ID, capabilities};
use std::{
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

fn clock() -> Duration {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let provider: Arc<dyn Provider> = Arc::new(AudioSilo::new()?);
    let binding = Binding::public(SELECTION_ID, capabilities(), Some(provider), None);
    let keys = [Key::Title("B0CJWTXLPJ".into())];
    let deadline = Deadline::new(clock() + Duration::from_secs(15), clock);
    let report = runtime.block_on(get(&binding, "reader", require("us")?, &keys, deadline))?;
    println!("complete: {}", report.complete());
    for entry in &report.entries {
        match &entry.result {
            Ok(record) => println!("{}: {:?}", entry.requested.asin(), record.fields.title),
            Err(issue) => println!("{}: {issue}", entry.requested.asin()),
        }
    }
    Ok(())
}
```

`details::get` reduces each answer to one record or an `Issue`. Use
`Binding::read` with a `Grant` to see every candidate with its evidence and
assessment, including one that is not listed for the marketplace. A host that
switches between installed sources can bind the provider to `Sources` instead:
`sources.bind(Selection::Custom(SELECTION_ID.into()), Profiled::new(profile, provider))`.

`examples/lookup.rs` is a runnable version:
`cargo run --example lookup -- us B0CJWTXLPJ` (add `--unlisted` for
`RegionPolicy::Unlisted`).

## Configuration

`AudioSilo::new()` uses the defaults; `AudioSilo::builder()` changes them:

| Option | Default | Meaning |
|---|---|---|
| `origin(url)` | `https://meta.audiosilo.app` | AudioSilo deployment. `https` with no path, query or fragment (a trailing `/` is ignored); plain `http` only for `localhost`, `127.0.0.1` and `[::1]`. |
| `user_agent(text)` | `audiosilo-adapter/<version>` | `User-Agent` of every request. |
| `descriptions(bool)` | `true` | `false` leaves `Fields::description` unset (see "Data source and licensing"). |
| `region_policy(policy)` | `RegionPolicy::Listed` | Which evidence connects an ASIN to the marketplace (see below). |

`build()` returns a `BuildError` for an unacceptable origin or user agent.
The HTTP client follows no redirects and gives up connecting after 10
seconds; the caller's deadline bounds every request, including its body.

## Behaviour

For each title ASIN the adapter calls `GET /api/v1/lookup?asin=…`, which
names a work and one of its recordings, then `GET /api/v1/works/{id}`. Up to
four ASINs are processed at once. Parts of one call that ask for the same ASIN
share a lookup, and each work is fetched once per call. There are no retries.

The adapter accepts only the ids that `details::product::id` builds for a
title: Audible ASINs scoped to a marketplace. Episodes, ISBNs and the search
port are not supported.

### Evidence

The adapter checks what only it can: that lookup and the work document agree
on the recording and its ASIN. It then reports what AudioSilo states, and
audible-rs decides whether that answers the request:

| `Evidence` member | Content |
|---|---|
| `subject` | `Recording` |
| `ids` | `audiosilo`/`recording` (`{work}/{recording}`, because AudioSilo's recording ids are unique only within a work), `audiosilo`/`work`, and the recording's regional `audible`/`asin` ids |
| `path` | Empty, except for the link that `RegionPolicy::Unlisted` adds |
| `regions` | The regions the recording lists. `exhaustive`, because the API returns every listing AudioSilo has; not if an entry was unusable or `Unlisted` added a link |

About 9,300 recordings list several ASINs for one region (AudioSilo data of
2026-12-22). All of them are reported, and each one confirms the recording.

AudioSilo uses the same eleven region codes as audible-rs (`us`, `uk`, `de`,
…; `uk`, not `gb`). A region that is not listed only means that AudioSilo has
no entry for it, not that the recording is unavailable there. The German
edition of *Der Astronaut* (ASIN `3837155668`) is listed only under `uk` and
`us`, so a `de` request gets `Mismatch` under the default
`RegionPolicy::Listed`.
`RegionPolicy::Unlisted` also accepts the recording lookup named when it lists
this exact ASIN only under other regions and lists no ASIN at all for the
requested region. It does not if any entry of that list is unusable. The proof is then the link in `path`, so `Outcome::actual`
stays `None`. `Grant::allow_unlisted` does not replace this setting: it needs
a recording id that the host already knows, and a lookup by an ASIN of a region
that is listed.

### Reviewing a missing region

With the default policy, a host can offer such a recording to the user with
audible-rs's `details::display`: preview it, accept or reject it, and change
that decision later. This works only if AudioSilo lists no ASIN at all for the
region; a different ASIN there is a conflict that cannot be accepted.

The host provides the store for these decisions, and only `details::display`
applies them: `details::get` and `Sources::read` still report `Mismatch`. See
"Reviewing a missing market" in audible-rs's `docs/architecture.md`.

Do not combine this with `RegionPolicy::Unlisted`. Its link makes the region
look listed, so the review would no longer show that it is missing.

audible-rs can also select a match provisionally by itself, but only if the
provider attests three facts for every record of an answer
(`comparison::Coverage`). The adapter attests none of them, so a missing region
always needs the user's decision:

| Flag | Why it is not set |
|---|---|
| `observed_markets` | AudioSilo files some ASINs that were submitted without a region under `us`, and its API does not show which |
| `complete_narrators` | A few recordings credit only some of their narrators, and nothing marks them |
| `spoken_languages` | The language is mostly that of the Audible listing, which is occasionally wrong |

### Results

Results are those of `details::get` and `Sources::read`; where `Binding::read`
says more, the table adds it.

| Situation | Result |
|---|---|
| Lookup's recording lists the ASIN for the region | `Ok(Record)` (`Use::Confirmed`) |
| Lookup's recording lists the ASIN only for other regions | `Err(Mismatch)`; `Binding::read` returns the record as `Use::Blocked`. If the recording lists other ASINs for the region it is `Use::Conflict`. `Unlisted` may accept it, see above |
| Several recordings, among them lookup's, list the ASIN for the region | `Err(Duplicate)`; `Binding::read` returns all of them and selects none, or fails with `Duplicate` too if there are more than eight |
| Episode, or any other kind of id | `Err(Unsupported)`, no request |
| ASIN is not exactly 10 uppercase ASCII letters or digits | `Err(Invalid)` for that part, no request (lookup is case-sensitive). Keys that audible-rs itself rejects (empty, surrounding whitespace, a comma) make the whole read fail with `Invalid` before the provider runs |
| Lookup `404` with AudioSilo's JSON error envelope | `Err(Missing)`: a complete, empty answer. Not in the catalogue, which says nothing about Audible; `report.complete()` stays true |
| Any other `404` (for example an HTML page) | `Err(Unavailable)` for that ASIN |
| `200` that is not `application/json`, not a JSON object, or larger than 2 MiB | `Err(Malformed)` for that ASIN |
| `400` | `Err(Malformed)` for that ASIN |
| `500` or any other unexpected status | `Err(Unavailable)` for that ASIN; the batch continues |
| `429` | The batch stops with `RateLimited`: finished parts stay, the rest are reported with `report.interrupted == Some(RateLimited)`. `Retry-After` is not honoured; retrying is the caller's decision |
| `503`, a connection or transport error, or a timeout before the deadline | The batch stops in the same way with `Unavailable` |
| Deadline passed before or during a request | The batch stops with `Expired` |
| Lookup answer without a valid work id or recording id | `Err(Malformed)`; an empty recording id gives `Err(Mismatch)` |
| Work `404` after a successful lookup (inconsistent snapshot) | `Err(Unavailable)` |
| Work `301` (retired slug) | The JSON body's `redirect` slug (`[A-Za-z0-9_-]+`) is fetched once on the same origin; an invalid slug gives `Err(Malformed)`, a second `301` or a `301` without a JSON body `Err(Unavailable)`. `Location` is never followed |
| Work `id` differs from the slug fetched | `Err(Mismatch)` |
| `recordings` is `null`, or lacks lookup's recording, or that recording does not list the ASIN at all | `Err(Mismatch)` |
| `recordings` missing, or neither an array nor `null` | `Err(Malformed)` |
| The ASIN is listed for the region, but only on a recording that lookup did not name | `Err(Mismatch)` (conservative) |
| Lookup's recording id occurs twice in the work | `Err(Duplicate)` |

## Field mapping

| `Fields` member | AudioSilo source | Notes |
|---|---|---|
| `title`, `subtitle` | work | |
| `description` | work `description` | The core record's field (CC0-1.0 per AudioSilo's API), with an unknown text format; omitted with `descriptions(false)`. The CC BY-SA `community_description` is not mapped |
| `spoken` | recording `language` | One language, a BCP 47 tag (`en`, `de`) as both `original` and `tag` |
| `publisher` | recording `publisher` | Publisher of record; may differ from the imprint your marketplace shows |
| `release_date` | recording `release_date` | `YYYY`, `YYYY-MM` or `YYYY-MM-DD` |
| `first_published` | work `first_published` | `YYYY` or `YYYY-MM-DD` |
| `runtime` | recording `runtime_min` | Whole minutes when it is an integer. Precision is `Unknown`: AudioSilo does not document its rounding |
| `abridged` | recording `abridgement`, else `abridged` when true | `None` when AudioSilo does not know |
| `isbns` | recording `isbn` | Every entry as spelled: medium `Audio`, subject `Edition`, scope `Unknown`, because the API leaves out an ISBN's marketplace |
| `authors` | work `authors` | `roles` is `None`; translators may appear here, because the work document does not state credit roles |
| `narrators` | recording `narrators` | `roles` is `None`. AudioSilo's order, which is not necessarily billing order (multi-narrator recordings may be alphabetical) |
| `series` | work `series` | `position` is AudioSilo's text (`"2"`, `"2.5"`, `"1-3.5"`); `sort` is `None`. `alternative_order` is `Some(true)` for a variant reading order (`ordering_of`), else `None`. Variants are kept in AudioSilo's order, after every primary series |
| `images` | recording `cover_url` | Kind and label `cover`, no dimensions; only `https` URLs with a host and no credentials, returned in their parsed, normalised form |
| `publication`, `dramatized`, `contributors`, `categories`, `ratings` | — | Not mapped. Genres are AudioSilo's own slugs, not Audible category ladders |

`publisher`, `release_date`, `runtime`, `isbns` and `images` describe the
AudioSilo recording as a whole and are the same for every regional ASIN it
lists. They may not match what the requested marketplace shows: an ISBN, for
example, can be another marketplace's identifier, and `release_date` the
recording's first release rather than this ASIN's.

Contributor and series `ids` are AudioSilo slugs with the issuer `audiosilo`
and the scheme `person` or `series` (resolvable at `/api/v1/people/{id}` and
`/api/v1/series/{id}`). Explicit empty strings, empty lists and credits
without a name are kept, following the `Fields` convention that `None` means
unstated. `Record::revision` is `None`, because AudioSilo states no version of
a record.

## Data source and licensing

The data comes from AudioSilo Meta (<https://meta.audiosilo.app>, source at
<https://github.com/kodestar/audiosilo-meta>). Its factual core (works,
recordings, people, series) is dedicated to the public domain under
CC0-1.0, and every field this adapter maps comes from that core.

The mapped `description` is the core work record's own `description`
field, which AudioSilo's API documents as part of the CC0 record
(community-written, never a publisher blurb). AudioSilo also serves a
separate CC BY-SA 4.0 text, `community_description`, from its community
layer; the adapter does not read it. AudioSilo's
[LICENSING.md](https://github.com/kodestar/audiosilo-meta/blob/main/LICENSING.md)
lists "work descriptions" under CC BY-SA 4.0; that refers to the community
layer. `descriptions(false)` leaves `description` unset for hosts that do
not want community-written text, or that prefer not to rely on this
labelling.

Cover URLs point at third-party images that AudioSilo does not license;
apply your own policy before fetching or showing them.

This crate's code is MIT-licensed (see `LICENSE`).

## Privacy

Only the requested ASINs, and the work ids AudioSilo returns, are sent to the
configured origin, with the configured `User-Agent`. No credentials, profile
names or library data are sent.

## Rate limits

The public deployment allows 100 requests per second per client address
with a burst of 400 (an IPv6 client counts as its /64), and answers `429`
beyond that. Each ASIN costs up to two requests (three after a retired-slug
redirect); the adapter keeps at most four requests in flight, does not retry,
and stops the batch on `429` (`RateLimited`) or `503` (`Unavailable`).

## Testing

- `cargo test --locked` runs the offline tests against a local fixture
  server, including audible-rs's provider contract, plus this README's example as a doctest (compiled, not run).
- `cargo test --locked --test live_audiosilo -- --ignored` queries the live
  catalogue; it depends on AudioSilo being reachable and its sample records
  staying as they are.
- `cargo run --locked --example lookup -- us B0CJWTXLPJ` prints a live
  lookup.
- CI runs formatting, Clippy, tests, Rustdoc, and security checks for merge
  requests, default-branch pushes, and protected release tags. Rust jobs need
  the protected, masked CI/CD variable `AUDIBLE_RS_TOKEN` with read-only access
  to the pinned private dependency.
- Full MR verification runs on a maintainer-owned `codex/*` branch targeting
  protected `main`. GitLab makes the protected token available only on trusted
  refs. For contributions from forks, review the proposed code before bringing
  it into a maintainer branch for full verification.
- The `live` job queries the live catalogue on a weekly protected-`main`
  schedule with `LIVE_SCHEDULE=true`, or manually on a protected ref.
  Renovate uses its own protected schedule with `RENOVATE_SCHEDULE=true`
  and a separate `RENOVATE_TOKEN`.


## Versioning

The crate stays on 0.x. The minor version goes up whenever the pinned
audible-rs revision or the public API changes; the patch version for mapping
and behaviour fixes. See `CHANGELOG.md`.
